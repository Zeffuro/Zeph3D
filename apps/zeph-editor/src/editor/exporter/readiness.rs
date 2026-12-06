use std::{fmt, fs::File, path::Path};

#[cfg(test)]
use std::fs;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_pack::export::{PlayerHeader, check_delivery_destination};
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

    pub fn validate_delivery(self, hash: Option<&str>) -> Result<()> {
        ensure!(
            self.package_target().local() || valid_hash(hash),
            "{} assembly requires a BLAKE3 hash from the player build.",
            self.label()
        );
        Ok(())
    }

    pub fn package_target(self) -> zeph_pack::Target {
        match self {
            Self::CurrentHost => zeph_pack::Target::CurrentHost,
            Self::Windows => zeph_pack::Target::Windows,
            Self::Linux => zeph_pack::Target::Linux,
            Self::Macos => zeph_pack::Target::Macos,
        }
    }

    #[cfg(test)]
    fn host() -> Self {
        match std::env::consts::OS {
            "windows" => Self::Windows,
            "linux" => Self::Linux,
            "macos" => Self::Macos,
            _ => Self::CurrentHost,
        }
    }
}

fn valid_hash(hash: Option<&str>) -> bool {
    hash.is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[derive(Debug)]
pub(super) enum Check {
    Ready(String),
    Warning(String),
    Pending(String),
    Blocked(String),
    Unsupported(String),
}

impl Check {
    pub fn blocked(&self) -> bool {
        matches!(
            self,
            Self::Pending(_) | Self::Blocked(_) | Self::Unsupported(_)
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum Verification {
    Header,
    ArtifactHash,
}

pub(super) struct Report {
    pub player: Check,
    pub destination: Check,
    pub nvidia: Check,
}

impl Report {
    pub fn can_validate(&self) -> bool {
        !self.player.blocked() && !self.nvidia.blocked()
    }

    pub fn can_export(&self) -> bool {
        self.can_validate() && !self.destination.blocked()
    }

    pub fn inspect(
        root: &Path,
        preset: &Preset,
        replace: bool,
        resume: bool,
        nvidia_enabled: bool,
        batch: bool,
        verification: Verification,
    ) -> Self {
        let player = match inspect_player(root, preset, verification) {
            Ok(check) => check,
            Err(error) => match error.downcast_ref::<UnsupportedPlayer>() {
                Some(unsupported) => Check::Unsupported(unsupported.to_string()),
                None => Check::Blocked(format!("Missing toolchain/artifact. {error:#}")),
            },
        };

        let output = preset.output.trim();
        let destination = if output.is_empty() {
            Check::Pending("Choose an output folder to export the package.".into())
        } else {
            let target = preset.target.package_target();
            let check = |path: std::path::PathBuf| {
                check_delivery_destination(
                    root,
                    &path,
                    replace || (resume && path.exists()),
                    target,
                )
            };
            let result = if batch {
                super::batch::output_path(root, Path::new(output)).and_then(|root| {
                    if root.exists() || replace {
                        check(root.join(target.directory()))
                    } else {
                        Ok(())
                    }
                })
            } else {
                job::resolve_path(root, Path::new(output)).and_then(check)
            };
            match result {
                Ok(()) if replace => Check::Ready(
                    "Existing package structure found. Export checks the manifest before replacement."
                        .into(),
                ),
                Ok(()) if resume => Check::Ready("Existing packages will be compared against the selected inputs.".into()),
                Ok(()) => Check::Ready("Output name is available in its parent folder.".into()),
                Err(error) => Check::Blocked(format!("{error:#}")),
            }
        };

        Self {
            player,
            destination,
            nvidia: check_nvidia(
                if preset.target.package_target().local() {
                    preset.nvidia
                } else {
                    ExportPolicy::Omit
                },
                nvidia_enabled,
            ),
        }
    }
}

fn inspect_player(root: &Path, preset: &Preset, verification: Verification) -> Result<Check> {
    let specified = Path::new(preset.player.trim());
    let path = job::player_path(root, specified)?;
    let check = check_player_for(&path, preset.target).with_context(|| {
        if specified.as_os_str().is_empty() {
            format!(
                "Choose a player executable or install one beside the editor ({})",
                path.display()
            )
        } else {
            format!("Choose a compatible player executable ({})", path.display())
        }
    })?;
    preset
        .target
        .validate_delivery(preset.player_blake3.as_deref())?;
    if let Some(expected) = &preset.player_blake3 {
        if matches!(verification, Verification::Header) {
            return Ok(Check::Pending(
                "Check readiness to verify the player artifact hash.".into(),
            ));
        }
        let actual = blake3::Hasher::new()
            .update_reader(File::open(&path)?)?
            .finalize()
            .to_hex();
        ensure!(
            actual.as_str().eq_ignore_ascii_case(expected),
            "Player hash does not match the profile"
        );
    }
    if preset.target.package_target().local() {
        Ok(check)
    } else {
        Ok(Check::Ready(
            "Can assemble from verified player artifact. Requires native runner to validate."
                .into(),
        ))
    }
}

#[cfg(test)]
pub(super) fn check_player(path: &Path) -> Result<Check> {
    check_player_for(path, Target::CurrentHost)
}

#[derive(Debug)]
enum UnsupportedPlayer {
    Architecture(Target),
    UniversalContainer(Target),
}

impl fmt::Display for UnsupportedPlayer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (target, reason) = match self {
            Self::Architecture(target) => (target, "an unrecognized architecture"),
            Self::UniversalContainer(target) => (target, "an unsupported universal Mach-O format"),
        };
        write!(
            formatter,
            "Unsupported. The {} player uses {reason}.",
            target.label()
        )
    }
}

impl std::error::Error for UnsupportedPlayer {}

pub(super) fn check_player_for(path: &Path, target: Target) -> Result<Check> {
    let package_target = target.package_target();
    let header = PlayerHeader::inspect_for_target(path, package_target)?;
    match header {
        PlayerHeader::ShellLauncher => {
            return Ok(Check::Warning(
                "The player architecture could not be confirmed. Use Checked export on the intended host to verify the packaged player."
                    .into(),
            ));
        }
        PlayerHeader::Binary {
            architecture: None, ..
        } => {
            return Err(UnsupportedPlayer::Architecture(target).into());
        }
        PlayerHeader::UniversalMachO {
            native_format: false,
            ..
        } => {
            return Err(UnsupportedPlayer::UniversalContainer(target).into());
        }
        PlayerHeader::UniversalMachO { architectures, .. } if architectures.is_empty() => {
            return Err(UnsupportedPlayer::Architecture(target).into());
        }
        _ => {}
    }
    if !package_target.local() {
        return Ok(Check::Warning("Requires native runner to validate".into()));
    }
    let editor = std::env::consts::ARCH;
    let other = match header {
        PlayerHeader::Binary {
            architecture: Some(architecture),
            ..
        } if architecture != editor => Some(architecture.to_owned()),
        PlayerHeader::UniversalMachO { architectures, .. } if !architectures.contains(editor) => {
            Some(architectures.iter().collect::<Vec<_>>().join(", "))
        }
        _ => None,
    };
    if let Some(architectures) = other {
        Ok(Check::Warning(format!(
            "The player targets {architectures} and the editor targets {editor}. Use Checked export on the intended host to verify the packaged player."
        )))
    } else {
        Ok(Check::Ready(format!(
            "Can build here with {}.",
            path.display()
        )))
    }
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
pub(super) fn write_player_fixture(path: &Path, target: Target, arm: bool) -> Result<()> {
    let target = if target.is_current() {
        Target::host()
    } else {
        target
    };
    let mut bytes = [0; 90];
    match target {
        Target::Windows => {
            let machine: u16 = if arm { 0xaa64 } else { 0x8664 };
            bytes[..2].copy_from_slice(b"MZ");
            bytes[60] = 64;
            bytes[64..68].copy_from_slice(b"PE\0\0");
            bytes[68..70].copy_from_slice(&machine.to_le_bytes());
            bytes[86..90].copy_from_slice(&[2, 0, 0x0b, 0x02]);
        }
        Target::Linux => {
            let machine: u16 = if arm { 183 } else { 62 };
            bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
            bytes[16] = 2;
            bytes[18..20].copy_from_slice(&machine.to_le_bytes());
            bytes[24] = 1;
        }
        Target::Macos => {
            let cpu_type: u32 = if arm { 0x0100_000c } else { 0x0100_0007 };
            bytes[..4].copy_from_slice(b"\xcf\xfa\xed\xfe");
            bytes[4..8].copy_from_slice(&cpu_type.to_le_bytes());
            bytes[12] = 2;
        }
        Target::CurrentHost => unreachable!(),
    }
    fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_target_requires_a_hash_for_cross_platform_assembly() -> Result<()> {
        Target::CurrentHost.validate_delivery(None)?;
        let host = Target::host();
        host.validate_delivery(None)?;
        for target in Target::ALL
            .into_iter()
            .filter(|target| !target.is_current() && *target != host)
        {
            let error = target.validate_delivery(None).unwrap_err().to_string();
            assert!(error.contains(target.label()));
            assert!(error.contains("BLAKE3 hash"));
            target.validate_delivery(Some(&"a".repeat(64)))?;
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
        let root = tempfile::tempdir()?;
        let player = root.path().join("player");
        write_player_fixture(&player, Target::CurrentHost, use_arm)?;
        assert!(
            matches!(check_player(&player)?, Check::Warning(message) if message.contains(expected) && message.contains("Checked export"))
        );
        Ok(())
    }

    #[test]
    fn export_readiness_blocks_an_unrecognized_local_binary_architecture() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let player = root.join("player");
        write_player_fixture(&player, Target::CurrentHost, false)?;
        let preset = Preset {
            player: "player".into(),
            output: "game".into(),
            ..Preset::default()
        };
        let inspect = || {
            Report::inspect(
                root,
                &preset,
                false,
                false,
                false,
                false,
                Verification::Header,
            )
        };
        assert!(inspect().can_export());

        let mut bytes = fs::read(&player)?;
        let machine = match Target::host() {
            Target::Windows => 68..70,
            Target::Linux => 18..20,
            Target::Macos => 4..8,
            Target::CurrentHost => unreachable!(),
        };
        bytes[machine].fill(0xff);
        fs::write(&player, bytes)?;
        let unsupported = inspect();
        assert!(!unsupported.can_validate());
        assert!(!unsupported.can_export());
        assert!(matches!(unsupported.player, Check::Unsupported(message)
            if message.contains("unrecognized architecture")));
        assert!(check_player(&player).unwrap_err().is::<UnsupportedPlayer>());
        Ok(())
    }

    #[test]
    fn export_readiness_checks_paths_and_requires_player_hash_verification() -> Result<()> {
        let root = tempfile::tempdir()?;
        let root = root.path();
        let mut preset = Preset {
            player: "player".into(),
            output: "missing/game".into(),
            ..Preset::default()
        };
        let inspect = |preset: &Preset, verification| {
            Report::inspect(root, preset, false, false, false, false, verification)
        };
        let missing = inspect(&preset, Verification::Header);
        assert!(matches!(missing.player, Check::Blocked(_)));
        assert!(matches!(missing.destination, Check::Blocked(_)));
        let player = root.join("player");
        write_player_fixture(&player, preset.target, false)?;
        assert!(inspect(&preset, Verification::Header).can_validate());
        assert!(!inspect(&preset, Verification::Header).can_export());
        preset.output = "game".into();
        assert!(inspect(&preset, Verification::Header).can_export());

        preset.target = [Target::Windows, Target::Linux]
            .into_iter()
            .find(|target| !target.package_target().local())
            .unwrap();
        write_player_fixture(&player, preset.target, false)?;
        preset.player_blake3 = Some("0".repeat(64));
        let pending = inspect(&preset, Verification::Header);
        assert!(matches!(pending.player, Check::Pending(_)));
        assert!(!pending.can_export());
        let mismatch = inspect(&preset, Verification::ArtifactHash);
        assert!(matches!(mismatch.player, Check::Blocked(_)));
        preset.player_blake3 = Some(blake3::hash(&fs::read(&player)?).to_hex().to_string());
        let verified = inspect(&preset, Verification::ArtifactHash);
        assert!(verified.can_export());
        assert!(matches!(verified.player, Check::Ready(message)
            if message.contains("verified player artifact") && message.contains("Requires native runner")));
        Ok(())
    }

    #[test]
    fn export_readiness_distinguishes_unsupported_and_missing_cross_target_players() -> Result<()> {
        let root = tempfile::tempdir()?;
        let target = if cfg!(windows) {
            Target::Linux
        } else {
            Target::Windows
        };
        let player = root.path().join("player");
        write_player_fixture(&player, target, false)?;
        let mut bytes = fs::read(&player)?;
        let machine = if target == Target::Linux {
            18..20
        } else {
            68..70
        };
        bytes[machine].copy_from_slice(&[0xff, 0xff]);
        fs::write(&player, &bytes)?;
        let preset = Preset {
            target,
            player: "player".into(),
            player_blake3: Some(blake3::hash(&bytes).to_hex().to_string()),
            output: "game".into(),
            ..Preset::default()
        };
        let inspect = |preset: &Preset, verification| {
            Report::inspect(
                root.path(),
                preset,
                false,
                false,
                false,
                false,
                verification,
            )
        };
        for verification in [Verification::Header, Verification::ArtifactHash] {
            let unsupported = inspect(&preset, verification);
            assert!(!unsupported.can_validate());
            assert!(!unsupported.can_export());
            assert!(matches!(unsupported.player, Check::Unsupported(message)
                if message.starts_with("Unsupported.") && message.contains(target.label())));
        }
        let unhashed = Preset {
            player_blake3: None,
            ..preset.clone()
        };
        assert!(matches!(
            inspect(&unhashed, Verification::Header).player,
            Check::Unsupported(_)
        ));

        fs::remove_file(player)?;
        let missing = inspect(&preset, Verification::ArtifactHash);
        assert!(!missing.can_export());
        assert!(matches!(missing.player, Check::Blocked(message)
            if message.starts_with("Missing toolchain/artifact.")));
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
