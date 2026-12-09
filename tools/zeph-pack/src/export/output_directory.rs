use std::{
    fs::{self, Metadata},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

/// Resolve an ordinary directory below a canonical parent. Return `None` if it is absent.
pub fn existing_output_directory(path: &Path) -> Result<Option<PathBuf>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("inspect {}", path.display())),
    };
    let ordinary_directory =
        || format!("Choose an ordinary output directory at {}", path.display());
    ensure!(
        metadata.is_dir() && !is_link(&metadata),
        ordinary_directory()
    );
    let resolved = path
        .canonicalize()
        .with_context(|| format!("find output directory {}", path.display()))?;
    if resolved != path {
        // Windows may return the on-disk leaf spelling for a case variant.
        ensure!(
            resolved.parent() == path.parent() && same_leaf_ignoring_case(path, &resolved),
            ordinary_directory()
        );
        let metadata =
            fs::symlink_metadata(path).with_context(|| format!("inspect {}", path.display()))?;
        ensure!(
            metadata.is_dir() && !is_link(&metadata),
            ordinary_directory()
        );
    }
    Ok(Some(resolved))
}

#[cfg(windows)]
fn same_leaf_ignoring_case(path: &Path, resolved: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};

    let (Some(input), Some(actual)) = (path.file_name(), resolved.file_name()) else {
        return false;
    };
    let input: Vec<u16> = input.encode_wide().collect();
    let actual: Vec<u16> = actual.encode_wide().collect();
    let (Ok(input_len), Ok(actual_len)) = (i32::try_from(input.len()), i32::try_from(actual.len()))
    else {
        return false;
    };
    // Both UTF-16 buffers remain valid for the explicit lengths passed to Windows.
    unsafe {
        CompareStringOrdinal(input.as_ptr(), input_len, actual.as_ptr(), actual_len, 1)
            == CSTR_EQUAL
    }
}

#[cfg(not(windows))]
fn same_leaf_ignoring_case(_: &Path, _: &Path) -> bool {
    false
}

pub(super) fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.is_symlink()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn export_output_directory_ignores_only_windows_leaf_casing() {
        assert!(same_leaf_ignoring_case(
            Path::new("ÉCOLE"),
            Path::new("École")
        ));
        assert!(!same_leaf_ignoring_case(
            Path::new("PROGRA~1"),
            Path::new("Program Files")
        ));
    }
}
