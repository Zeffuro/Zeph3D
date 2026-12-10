use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};

use super::Target;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerHeader {
    Binary {
        target: Target,
        architecture: Option<&'static str>,
    },
    UniversalMachO {
        architectures: MachArchitectures,
        /// Uses the FAT magic accepted by the macOS executable loader.
        native_format: bool,
    },
    ShellLauncher,
}

/// CPU families recognized in a universal Mach-O header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MachArchitectures(u8);

impl MachArchitectures {
    pub fn contains(self, architecture: &str) -> bool {
        self.iter().any(|name| name == architecture)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = &'static str> {
        MACH_ARCHITECTURES
            .into_iter()
            .enumerate()
            .filter_map(move |(index, (_, name))| (self.0 & (1 << index) != 0).then_some(name))
    }
}

impl PlayerHeader {
    /// Also checks the selected target and local Unix execute permission.
    pub fn inspect_for_target(path: &Path, target: Target) -> Result<Self> {
        inspect(path, Some(target.resolved()))
    }
}

/// Classifies the file header without checking host compatibility or permissions.
pub fn inspect_player_header(path: &Path) -> Result<PlayerHeader> {
    inspect(path, None)
}

fn inspect(path: &Path, expected_target: Option<Target>) -> Result<PlayerHeader> {
    let metadata = fs::metadata(path).context("Inspect player file")?;
    ensure!(metadata.is_file(), "Player must be a regular file");
    let mut file = File::open(path).context("Open player file")?;
    let mut header = Vec::with_capacity(64);
    (&mut file)
        .take(64)
        .read_to_end(&mut header)
        .context("Read player header")?;

    let shebang = header.strip_prefix(b"#!").is_some_and(|rest| {
        rest.iter()
            .take_while(|byte| **byte != b'\n')
            .find(|byte| **byte != b' ' && **byte != b'\t')
            .is_some_and(|byte| *byte == b'/')
    });
    let result = if shebang && expected_target.is_none_or(|target| cfg!(unix) && target.local()) {
        PlayerHeader::ShellLauncher
    } else {
        let target = match header.as_slice() {
            [b'M', b'Z', ..] => Target::Windows,
            [0x7f, b'E', b'L', b'F', ..] => Target::Linux,
            [0xfe, 0xed, 0xfa, 0xce | 0xcf, ..]
            | [0xce | 0xcf, 0xfa, 0xed, 0xfe, ..]
            | [0xca, 0xfe, 0xba, 0xbe | 0xbf, ..]
            | [0xbe | 0xbf, 0xba, 0xfe, 0xca, ..] => Target::Macos,
            _ => bail!("Player file has no recognized executable header"),
        };
        if let Some(expected) = expected_target {
            ensure!(
                target == expected,
                "This is a {} executable. Select a {} player.",
                target_label(target),
                target_label(expected)
            );
        }
        let binary = |architecture| PlayerHeader::Binary {
            target,
            architecture,
        };
        match target {
            Target::Windows => binary(pe_architecture(&mut file, &header)?),
            Target::Linux => binary(elf_architecture(&header)?),
            Target::Macos => mach_header(&mut file, &header)?,
            Target::CurrentHost => unreachable!("recognized player format"),
        }
    };
    #[cfg(unix)]
    if expected_target.is_some_and(|target| target.local()) {
        zeph_fs::check_executable_access(&file, path).with_context(|| {
            format!(
                "Player file needs executable permission (chmod +x): {}",
                path.display()
            )
        })?;
    }
    Ok(result)
}

fn target_label(target: Target) -> &'static str {
    match target {
        Target::CurrentHost => "Current host",
        Target::Windows => "Windows",
        Target::Linux => "Linux",
        Target::Macos => "macOS",
    }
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

const MACH_ARCHITECTURES: [(u32, &str); 4] = [
    (7, "x86"),
    (0x0100_0007, "x86_64"),
    (12, "arm"),
    (0x0100_000c, "aarch64"),
];
const MACH_HEADER_32_LEN: usize = 28;
const MACH_HEADER_64_LEN: usize = 32;

#[derive(Clone, Copy)]
enum MachByteOrder {
    Big,
    Little,
}

impl MachByteOrder {
    fn u32(self, field: &[u8]) -> u32 {
        let bytes = field.try_into().expect("32-bit Mach-O field");
        match self {
            Self::Big => u32::from_be_bytes(bytes),
            Self::Little => u32::from_le_bytes(bytes),
        }
    }

    fn u64(self, field: &[u8]) -> u64 {
        let bytes = field.try_into().expect("64-bit Mach-O field");
        match self {
            Self::Big => u64::from_be_bytes(bytes),
            Self::Little => u64::from_le_bytes(bytes),
        }
    }

    fn cpu(self, fields: &[u8]) -> MachCpu {
        MachCpu {
            kind: self.u32(&fields[..4]),
            subtype: self.u32(&fields[4..8]),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct MachCpu {
    kind: u32,
    subtype: u32,
}

fn mach_header(file: &mut File, header: &[u8]) -> Result<PlayerHeader> {
    let (order, fat64) = match header {
        [0xca, 0xfe, 0xba, width @ (0xbe | 0xbf), ..] => (MachByteOrder::Big, *width == 0xbf),
        [width @ (0xbe | 0xbf), 0xba, 0xfe, 0xca, ..] => (MachByteOrder::Little, *width == 0xbf),
        _ => {
            let (cpu, _) = thin_mach_cpu(header)?;
            return Ok(PlayerHeader::Binary {
                target: Target::Macos,
                architecture: MACH_ARCHITECTURES
                    .iter()
                    .find_map(|&(kind, name)| (kind == cpu.kind).then_some(name)),
            });
        }
    };
    Ok(PlayerHeader::UniversalMachO {
        architectures: fat_mach_architectures(file, header, order, fat64)?,
        native_format: !fat64 && matches!(order, MachByteOrder::Big),
    })
}

fn thin_mach_cpu(header: &[u8]) -> Result<(MachCpu, bool)> {
    const MH_EXECUTE: u32 = 2;
    let (order, wide) = match header {
        [0xfe, 0xed, 0xfa, width @ (0xce | 0xcf), ..] => (MachByteOrder::Big, *width == 0xcf),
        [width @ (0xce | 0xcf), 0xfa, 0xed, 0xfe, ..] => (MachByteOrder::Little, *width == 0xcf),
        _ => bail!(INVALID_HEADER),
    };
    let minimum = if wide {
        MACH_HEADER_64_LEN
    } else {
        MACH_HEADER_32_LEN
    };
    ensure!(
        header.len() >= minimum && order.u32(&header[12..16]) == MH_EXECUTE,
        INVALID_HEADER
    );
    Ok((order.cpu(&header[4..12]), wide))
}

struct MachSlice {
    offset: u64,
    end: u64,
    cpu: MachCpu,
}

fn fat_mach_architectures(
    file: &mut File,
    header: &[u8],
    order: MachByteOrder,
    fat64: bool,
) -> Result<MachArchitectures> {
    const FAT_HEADER_LEN: u64 = 8;
    const MAX_SLICES: u32 = 64;
    const CPU_ARCH_ABI64: u32 = 0x0100_0000;

    let count = order.u32(header.get(4..8).context(INVALID_HEADER)?);
    ensure!((1..=MAX_SLICES).contains(&count), INVALID_HEADER);
    let file_len = file.metadata().context(INVALID_HEADER)?.len();
    let entry_size = if fat64 { 32 } else { 20 };
    let table_size = count as usize * entry_size;
    let table_end = FAT_HEADER_LEN + table_size as u64;
    ensure!(table_end <= file_len, INVALID_HEADER);
    let mut table = vec![0; table_size];
    file.seek(SeekFrom::Start(FAT_HEADER_LEN))
        .context(INVALID_HEADER)?;
    file.read_exact(&mut table).context(INVALID_HEADER)?;
    let mut slices = Vec::<MachSlice>::with_capacity(count as usize);
    let mut architectures = MachArchitectures(0);
    for entry in table.chunks_exact(entry_size) {
        let cpu = order.cpu(entry);
        let (offset, size, align) = if fat64 {
            (
                order.u64(&entry[8..16]),
                order.u64(&entry[16..24]),
                order.u32(&entry[24..28]),
            )
        } else {
            (
                u64::from(order.u32(&entry[8..12])),
                u64::from(order.u32(&entry[12..16])),
                order.u32(&entry[16..20]),
            )
        };
        let end = offset.checked_add(size).context(INVALID_HEADER)?;
        let alignment = 1u64.checked_shl(align).context(INVALID_HEADER)?;
        ensure!(
            offset >= table_end
                && size >= MACH_HEADER_32_LEN as u64
                && end <= file_len
                && (fat64 || u32::try_from(end).is_ok())
                && offset.is_multiple_of(alignment)
                && slices.iter().all(|slice| {
                    cpu != slice.cpu && (end <= slice.offset || offset >= slice.end)
                }),
            INVALID_HEADER
        );
        let mut thin_header = [0; MACH_HEADER_64_LEN];
        let header_len = size.min(MACH_HEADER_64_LEN as u64) as usize;
        file.seek(SeekFrom::Start(offset)).context(INVALID_HEADER)?;
        file.read_exact(&mut thin_header[..header_len])
            .context(INVALID_HEADER)?;
        let (thin_cpu, wide) = thin_mach_cpu(&thin_header[..header_len])?;
        ensure!(cpu == thin_cpu, INVALID_HEADER);
        if let Some(index) = MACH_ARCHITECTURES
            .iter()
            .position(|&(kind, _)| kind == cpu.kind)
        {
            ensure!(wide == (cpu.kind & CPU_ARCH_ABI64 != 0), INVALID_HEADER);
            architectures.0 |= 1 << index;
        }
        slices.push(MachSlice { offset, end, cpu });
    }
    Ok(architectures)
}

#[cfg(test)]
mod tests {
    use super::*;

    const X86_64: u32 = 0x0100_0007;
    const ARM64: u32 = 0x0100_000c;
    const POWERPC: u32 = 18;
    const SLICE_STRIDE: usize = 256;

    fn write_u32(field: &mut [u8], value: u32, order: MachByteOrder) {
        let bytes = match order {
            MachByteOrder::Big => value.to_be_bytes(),
            MachByteOrder::Little => value.to_le_bytes(),
        };
        field.copy_from_slice(&bytes);
    }

    fn write_u64(field: &mut [u8], value: u64, order: MachByteOrder) {
        let bytes = match order {
            MachByteOrder::Big => value.to_be_bytes(),
            MachByteOrder::Little => value.to_le_bytes(),
        };
        field.copy_from_slice(&bytes);
    }

    fn thin_fixture(cpu: u32, subtype: u32) -> Vec<u8> {
        let wide = matches!(cpu, X86_64 | ARM64);
        let order = if cpu == POWERPC {
            MachByteOrder::Big
        } else {
            MachByteOrder::Little
        };
        let mut header = vec![0; if wide { 32 } else { 28 }];
        write_u32(
            &mut header[..4],
            if wide { 0xfeed_facf } else { 0xfeed_face },
            order,
        );
        write_u32(&mut header[4..8], cpu, order);
        write_u32(&mut header[8..12], subtype, order);
        write_u32(&mut header[12..16], 2, order);
        header
    }

    fn fat_fixture(fat64: bool, order: MachByteOrder, cpus: &[(u32, u32)]) -> Vec<u8> {
        let entry_size = if fat64 { 32 } else { 20 };
        let first_slice = (8 + entry_size * cpus.len()).next_multiple_of(SLICE_STRIDE);
        let mut file = vec![0; first_slice + SLICE_STRIDE * cpus.len()];
        write_u32(
            &mut file[..4],
            if fat64 { 0xcafe_babf } else { 0xcafe_babe },
            order,
        );
        write_u32(&mut file[4..8], cpus.len() as u32, order);
        for (index, &(cpu, subtype)) in cpus.iter().enumerate() {
            let thin_header = thin_fixture(cpu, subtype);
            let offset = first_slice + SLICE_STRIDE * index;
            file[offset..offset + thin_header.len()].copy_from_slice(&thin_header);
            let start = 8 + index * entry_size;
            let entry = &mut file[start..start + entry_size];
            write_u32(&mut entry[..4], cpu, order);
            write_u32(&mut entry[4..8], subtype, order);
            if fat64 {
                write_u64(&mut entry[8..16], offset as u64, order);
                write_u64(&mut entry[16..24], thin_header.len() as u64, order);
                write_u32(&mut entry[24..28], 8, order);
            } else {
                write_u32(&mut entry[8..12], offset as u32, order);
                write_u32(&mut entry[12..16], thin_header.len() as u32, order);
                write_u32(&mut entry[16..20], 8, order);
            }
        }
        file
    }

    #[test]
    fn player_header_distinguishes_shell_launcher_from_binary_with_unknown_architecture()
    -> Result<()> {
        let directory = tempfile::tempdir()?;
        let player = directory.path().join("player");
        fs::write(&player, b"#!/bin/sh\nexit 0\n")?;
        assert_eq!(inspect_player_header(&player)?, PlayerHeader::ShellLauncher);

        fs::write(&player, thin_fixture(POWERPC, 0))?;
        assert_eq!(
            inspect_player_header(&player)?,
            PlayerHeader::Binary {
                target: Target::Macos,
                architecture: None,
            }
        );
        Ok(())
    }

    #[test]
    fn universal_mach_reports_both_modern_families_for_each_table_format() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let player = directory.path().join("player");
        for (fat64, order, expected_native_format) in [
            (false, MachByteOrder::Big, true),
            (false, MachByteOrder::Little, false),
            (true, MachByteOrder::Big, false),
            (true, MachByteOrder::Little, false),
        ] {
            fs::write(
                &player,
                fat_fixture(fat64, order, &[(ARM64, 0), (X86_64, 3)]),
            )?;
            let PlayerHeader::UniversalMachO {
                architectures,
                native_format,
            } = inspect_player_header(&player)?
            else {
                panic!("Expected a universal Mach-O");
            };
            assert_eq!(native_format, expected_native_format);
            assert!(architectures.contains("aarch64"));
            assert!(architectures.contains("x86_64"));
            assert!(!architectures.contains("x86"));
            assert!(!architectures.is_empty());
            assert_eq!(architectures.iter().count(), 2);
        }
        Ok(())
    }

    #[test]
    fn universal_mach_keeps_known_families_alongside_unknown_slices() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let player = directory.path().join("player");
        fs::write(
            &player,
            fat_fixture(false, MachByteOrder::Big, &[(7, 3), (POWERPC, 0), (12, 0)]),
        )?;
        let PlayerHeader::UniversalMachO { architectures, .. } = inspect_player_header(&player)?
        else {
            panic!("Expected a universal Mach-O");
        };
        assert_eq!(architectures.iter().collect::<Vec<_>>(), ["x86", "arm"]);

        fs::write(
            &player,
            fat_fixture(false, MachByteOrder::Big, &[(POWERPC, 0)]),
        )?;
        let PlayerHeader::UniversalMachO { architectures, .. } = inspect_player_header(&player)?
        else {
            panic!("Expected a universal Mach-O");
        };
        assert!(architectures.is_empty());
        Ok(())
    }

    #[test]
    fn universal_mach_rejects_corrupt_tables_and_slices() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let player = directory.path().join("player");
        let valid = fat_fixture(false, MachByteOrder::Big, &[(ARM64, 0), (POWERPC, 0)]);
        for length in [4, 7, 8, 47, SLICE_STRIDE * 2 + 27] {
            fs::write(&player, &valid[..length])?;
            assert!(inspect_player_header(&player).is_err(), "length {length}");
        }
        let cases = [
            ("empty table", 4, 0u32.to_be_bytes()),
            ("slice starts within table", 16, 8u32.to_be_bytes()),
            ("unaligned slice", 24, 9u32.to_be_bytes()),
            ("empty slice", 20, 0u32.to_be_bytes()),
            ("truncated 64-bit slice", 20, 28u32.to_be_bytes()),
            ("overlapping slices", 20, 257u32.to_be_bytes()),
            ("out of file slice", 20, (valid.len() as u32).to_be_bytes()),
            ("alignment overflow", 24, 64u32.to_be_bytes()),
            ("mismatched CPU", 8, X86_64.to_be_bytes()),
            ("mismatched subtype", 12, 1u32.to_be_bytes()),
            (
                "mismatched width",
                SLICE_STRIDE,
                0xfeed_faceu32.to_le_bytes(),
            ),
            (
                "nested universal header",
                SLICE_STRIDE,
                0xcafe_babeu32.to_be_bytes(),
            ),
            (
                "unknown slice is a library",
                SLICE_STRIDE * 2 + 12,
                6u32.to_be_bytes(),
            ),
        ];
        for (name, start, replacement) in cases {
            let mut corrupted = valid.clone();
            corrupted[start..start + 4].copy_from_slice(&replacement);
            fs::write(&player, corrupted)?;
            assert!(inspect_player_header(&player).is_err(), "{name}");
        }
        fs::write(
            &player,
            fat_fixture(false, MachByteOrder::Big, &[(ARM64, 0), (ARM64, 0)]),
        )?;
        assert!(
            inspect_player_header(&player).is_err(),
            "duplicate CPU identity"
        );

        let cpus: Vec<_> = (0..=64).map(|subtype| (POWERPC, subtype)).collect();
        fs::write(&player, fat_fixture(false, MachByteOrder::Big, &cpus[..64]))?;
        assert!(inspect_player_header(&player).is_ok(), "64 slices");
        fs::write(&player, fat_fixture(false, MachByteOrder::Big, &cpus))?;
        assert!(inspect_player_header(&player).is_err(), "65 slices");
        Ok(())
    }

    #[test]
    fn universal_mach_rejects_overflowing_fat64_slice() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let player = directory.path().join("player");
        let mut bytes = fat_fixture(true, MachByteOrder::Big, &[(ARM64, 0)]);
        bytes[16..24].copy_from_slice(&(u64::MAX - 255).to_be_bytes());
        bytes[24..32].copy_from_slice(&512u64.to_be_bytes());
        fs::write(&player, bytes)?;
        assert!(inspect_player_header(&player).is_err());
        Ok(())
    }
}
