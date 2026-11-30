use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use zeph_pack::export::check_destination;
use zeph_streamline::ExportPolicy;

use super::{job, presets::Preset};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::editor) enum Target {
    #[default]
    CurrentHost,
    Windows,
    Linux,
    Macos,
}

impl Target {
    pub const ALL: [Self; 4] = [Self::CurrentHost, Self::Windows, Self::Linux, Self::Macos];

    pub fn label(self) -> &'static str {
        match self {
            Self::CurrentHost => "Current host",
            Self::Windows => "Windows",
            Self::Linux => "Linux",
            Self::Macos => "macOS",
        }
    }

    pub fn is_current(&self) -> bool {
        *self == Self::CurrentHost
    }

    pub fn validate(self) -> Result<()> {
        ensure!(
            self.is_current() || self == Self::host(),
            "{} export requires the editor and player on {}. Choose Current host to export here.",
            self.label(),
            self.label()
        );
        Ok(())
    }

    fn host() -> Self {
        match std::env::consts::OS {
            "windows" => Self::Windows,
            "linux" => Self::Linux,
            "macos" => Self::Macos,
            _ => Self::CurrentHost,
        }
    }
}

#[derive(Debug)]
pub(super) enum Check {
    Ready(String),
    Warning(String),
    Blocked(String),
}

impl Check {
    pub fn blocked(&self) -> bool {
        matches!(self, Self::Blocked(_))
    }
}

pub(super) struct Report {
    pub player: Check,
    pub destination: Check,
    pub nvidia: Check,
}

impl Report {
    pub fn inspect(root: &Path, preset: &Preset, replace: bool, nvidia_enabled: bool) -> Self {
        let specified = Path::new(preset.player.trim());
        let player = match preset.target.validate().and_then(|()| {
            let path = job::player_path(root, specified)?;
            check_player(&path).with_context(|| {
                if specified.as_os_str().is_empty() {
                    format!(
                        "Choose a player executable or install one beside the editor ({})",
                        path.display()
                    )
                } else {
                    format!("Choose a compatible player executable ({})", path.display())
                }
            })
        }) {
            Ok(check) => check,
            Err(error) => Check::Blocked(format!("{error:#}")),
        };

        let output = preset.output.trim();
        let destination = if output.is_empty() {
            Check::Warning("Choose an output folder to export the package.".into())
        } else {
            match job::resolve_path(root, Path::new(output))
                .and_then(|path| check_destination(root, &path, replace))
            {
                Ok(()) if replace => Check::Ready(
                    "Existing package structure found. Export checks the manifest before replacement."
                        .into(),
                ),
                Ok(()) => Check::Ready("Output name is available in its parent folder.".into()),
                Err(error) => Check::Blocked(format!("{error:#}")),
            }
        };

        Self {
            player,
            destination,
            nvidia: check_nvidia(preset.nvidia, nvidia_enabled),
        }
    }
}

pub(super) fn check_player(path: &Path) -> Result<Check> {
    let metadata = fs::metadata(path).context("Inspect player file")?;
    ensure!(metadata.is_file(), "Player must be a regular file");
    let mut file = File::open(path).context("Open player file")?;
    let mut header = Vec::with_capacity(64);
    (&mut file)
        .take(64)
        .read_to_end(&mut header)
        .context("Read player header")?;
    let shebang = cfg!(unix)
        && header.strip_prefix(b"#!").is_some_and(|rest| {
            rest.iter()
                .take_while(|byte| **byte != b'\n')
                .find(|byte| **byte != b' ' && **byte != b'\t')
                .is_some_and(|byte| *byte == b'/')
        });
    let architecture = if shebang {
        None
    } else {
        let format = match header.as_slice() {
            [b'M', b'Z', ..] => Target::Windows,
            [0x7f, b'E', b'L', b'F', ..] => Target::Linux,
            [0xfe, 0xed, 0xfa, 0xce | 0xcf, ..]
            | [0xce | 0xcf, 0xfa, 0xed, 0xfe, ..]
            | [0xca, 0xfe, 0xba, 0xbe | 0xbf, ..]
            | [0xbe | 0xbf, 0xba, 0xfe, 0xca, ..] => Target::Macos,
            _ => bail!("Player file has no recognized executable header"),
        };
        ensure!(
            format == Target::host(),
            "This is a {} executable. Select a {} player.",
            format.label(),
            Target::host().label()
        );
        match format {
            Target::Windows => pe_architecture(&mut file, &header),
            Target::Linux => elf_architecture(&header),
            Target::Macos => mach_architecture(&header),
            Target::CurrentHost => unreachable!("recognized player format"),
        }?
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o111 != 0,
            "Player file needs executable permission (chmod +x)"
        );
    }
    let editor = std::env::consts::ARCH;
    Ok(match architecture {
        Some(architecture) if architecture == editor => {
            Check::Ready(format!("{} has a host executable format.", path.display()))
        }
        Some(architecture) => Check::Warning(format!(
            "The player targets {architecture} and the editor targets {editor}. Use Checked export on the intended host to verify the packaged player."
        )),
        None => Check::Warning(
            "The player architecture could not be confirmed. Use Checked export on the intended host to verify the packaged player."
                .into(),
        ),
    })
}

const INVALID_HEADER: &str = "Player file has an invalid executable header";

fn pe_architecture(file: &mut File, header: &[u8]) -> Result<Option<&'static str>> {
    const EXECUTABLE_IMAGE: u16 = 0x0002;
    const DLL: u16 = 0x2000;

    let pointer = header.get(60..64).context(INVALID_HEADER)?;
    let offset = u32::from_le_bytes(pointer.try_into().expect("PE header pointer"));
    let mut pe = [0; 26];
    ensure!(offset >= 64, INVALID_HEADER);
    file.seek(SeekFrom::Start(u64::from(offset)))
        .context(INVALID_HEADER)?;
    file.read_exact(&mut pe).context(INVALID_HEADER)?;
    let characteristics = u16::from_le_bytes([pe[22], pe[23]]);
    let optional_magic = u16::from_le_bytes([pe[24], pe[25]]);
    ensure!(
        pe.starts_with(b"PE\0\0")
            && characteristics & (EXECUTABLE_IMAGE | DLL) == EXECUTABLE_IMAGE
            && matches!(optional_magic, 0x10b | 0x20b),
        INVALID_HEADER
    );
    Ok(match u16::from_le_bytes([pe[4], pe[5]]) {
        0x014c => Some("x86"),
        0x8664 => Some("x86_64"),
        0x01c0 | 0x01c2 | 0x01c4 => Some("arm"),
        0xaa64 => Some("aarch64"),
        _ => None,
    })
}

fn elf_architecture(header: &[u8]) -> Result<Option<&'static str>> {
    let [_, _, _, _, class, endian, 1, ..] = header else {
        bail!(INVALID_HEADER);
    };
    let minimum = match class {
        1 => 52,
        2 => 64,
        _ => bail!(INVALID_HEADER),
    };
    ensure!(header.len() >= minimum, INVALID_HEADER);
    let entry = &header[24..if *class == 1 { 28 } else { 32 }];
    ensure!(entry.iter().any(|byte| *byte != 0), INVALID_HEADER);
    let read: fn([u8; 2]) -> u16 = match endian {
        1 => u16::from_le_bytes,
        2 => u16::from_be_bytes,
        _ => bail!(INVALID_HEADER),
    };
    ensure!(
        matches!(read([header[16], header[17]]), 2 | 3),
        INVALID_HEADER
    );
    Ok(match read([header[18], header[19]]) {
        3 => Some("x86"),
        62 => Some("x86_64"),
        40 => Some("arm"),
        183 => Some("aarch64"),
        _ => None,
    })
}

fn mach_architecture(header: &[u8]) -> Result<Option<&'static str>> {
    let cpu_type = match header {
        [0xfe, 0xed, 0xfa, width, ..] if header.len() >= if *width == 0xcf { 32 } else { 28 } => {
            ensure!(header[12..16] == [0, 0, 0, 2], INVALID_HEADER);
            u32::from_be_bytes(header[4..8].try_into().expect("Mach-O CPU type"))
        }
        [width, 0xfa, 0xed, 0xfe, ..] if header.len() >= if *width == 0xcf { 32 } else { 28 } => {
            ensure!(header[12..16] == [2, 0, 0, 0], INVALID_HEADER);
            u32::from_le_bytes(header[4..8].try_into().expect("Mach-O CPU type"))
        }
        [0xca, 0xfe, 0xba, width, ..] if header.len() >= if *width == 0xbf { 40 } else { 28 } => {
            ensure!(header[4..8] != [0; 4], INVALID_HEADER);
            return Ok(None);
        }
        [width, 0xba, 0xfe, 0xca, ..] if header.len() >= if *width == 0xbf { 40 } else { 28 } => {
            ensure!(header[4..8] != [0; 4], INVALID_HEADER);
            return Ok(None);
        }
        _ => bail!(INVALID_HEADER),
    };
    Ok(match cpu_type {
        7 => Some("x86"),
        0x0100_0007 => Some("x86_64"),
        12 => Some("arm"),
        0x0100_000c => Some("aarch64"),
        _ => None,
    })
}

fn check_nvidia(policy: ExportPolicy, enabled: bool) -> Check {
    if policy == ExportPolicy::Omit {
        return Check::Ready("NVIDIA runtime will be omitted.".into());
    }
    let unavailable = if !cfg!(all(windows, target_arch = "x86_64")) {
        "NVIDIA runtime export requires Windows x64.".into()
    } else if !enabled {
        "Enable NVIDIA DLSS in Project Settings to include the runtime.".into()
    } else {
        match zeph_streamline::cache_root() {
            Ok(root)
                if zeph_streamline::destination(&root)
                    .join(zeph_streamline::BRIDGE_NAME)
                    .is_file() =>
            {
                return Check::Ready(
                    "NVIDIA setup files found. Preflight verifies the runtime and player support."
                        .into(),
                );
            }
            Ok(_) => "Run DLSS setup in Project Settings to install the NVIDIA runtime.".into(),
            Err(error) => format!("NVIDIA runtime cache is unavailable. {error:#}"),
        }
    };
    match policy {
        ExportPolicy::Require => Check::Blocked(unavailable),
        _ => Check::Warning(unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_target_requires_a_matching_host() -> Result<()> {
        Target::CurrentHost.validate()?;
        let host = Target::host();
        host.validate()?;
        for target in Target::ALL
            .into_iter()
            .filter(|target| !target.is_current() && *target != host)
        {
            let error = target.validate().unwrap_err().to_string();
            assert!(error.contains(target.label()));
            assert!(error.contains("Choose Current host"));
        }
        Ok(())
    }

    #[test]
    fn export_player_readiness_rejects_foreign_and_invalid_files() -> Result<()> {
        check_player(&std::env::current_exe()?)?;
        let root = tempfile::tempdir()?;
        let player = root.path().join("player");
        fs::write(&player, b"not an executable")?;
        assert!(
            check_player(&player)
                .unwrap_err()
                .to_string()
                .contains("no recognized executable header")
        );

        let (foreign_target, header) = if cfg!(windows) {
            (Target::Linux, b"\x7fELF".as_slice())
        } else {
            (Target::Windows, b"MZ".as_slice())
        };
        fs::write(&player, header)?;
        assert!(
            check_player(&player)
                .unwrap_err()
                .to_string()
                .contains(foreign_target.label())
        );

        let truncated = match Target::host() {
            Target::Windows => b"MZ".as_slice(),
            Target::Linux => b"\x7fELF".as_slice(),
            Target::Macos => b"\xcf\xfa\xed\xfe".as_slice(),
            Target::CurrentHost => unreachable!(),
        };
        fs::write(&player, truncated)?;
        assert!(
            check_player(&player)
                .unwrap_err()
                .to_string()
                .contains("invalid executable header")
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn export_player_readiness_requires_executable_permission_for_shebang() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir()?;
        let script = root.path().join("player");
        fs::write(&script, b"#!/bin/sh\nexit 0\n")?;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o644))?;
        assert!(
            check_player(&script)
                .unwrap_err()
                .to_string()
                .contains("executable permission")
        );
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755))?;
        assert!(
            matches!(check_player(&script)?, Check::Warning(message) if message.contains("Checked export"))
        );
        Ok(())
    }

    #[test]
    fn export_player_readiness_warns_for_a_different_architecture() -> Result<()> {
        let use_arm = std::env::consts::ARCH != "aarch64";
        let expected = if use_arm { "aarch64" } else { "x86_64" };
        let mut bytes = [0; 90];
        match Target::host() {
            Target::Windows => {
                let machine: u16 = if use_arm { 0xaa64 } else { 0x8664 };
                bytes[..2].copy_from_slice(b"MZ");
                bytes[60] = 64;
                bytes[64..68].copy_from_slice(b"PE\0\0");
                bytes[68..70].copy_from_slice(&machine.to_le_bytes());
                bytes[86..90].copy_from_slice(&[2, 0, 0x0b, 0x02]);
            }
            Target::Linux => {
                let machine: u16 = if use_arm { 183 } else { 62 };
                bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
                bytes[16] = 2;
                bytes[18..20].copy_from_slice(&machine.to_le_bytes());
                bytes[24] = 1;
            }
            Target::Macos => {
                let cpu_type: u32 = if use_arm { 0x0100_000c } else { 0x0100_0007 };
                bytes[..4].copy_from_slice(b"\xcf\xfa\xed\xfe");
                bytes[4..8].copy_from_slice(&cpu_type.to_le_bytes());
                bytes[12] = 2;
            }
            Target::CurrentHost => unreachable!(),
        }
        let root = tempfile::tempdir()?;
        let player = root.path().join("player");
        fs::write(&player, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&player, fs::Permissions::from_mode(0o755))?;
        }
        assert!(
            matches!(check_player(&player)?, Check::Warning(message) if message.contains(expected) && message.contains("Checked export"))
        );
        Ok(())
    }

    #[test]
    fn unavailable_nvidia_export_readiness_respects_policy() {
        assert!(matches!(
            check_nvidia(ExportPolicy::Omit, false),
            Check::Ready(_)
        ));
        assert!(matches!(
            check_nvidia(ExportPolicy::IfAvailable, false),
            Check::Warning(_)
        ));
        assert!(check_nvidia(ExportPolicy::Require, false).blocked());
    }
}
