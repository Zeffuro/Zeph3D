use std::{io, path::Path};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn install_directory(stage: &Path, output: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    renameat_with(CWD, stage, CWD, output, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
pub fn install_directory(stage: &Path, output: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut path: Vec<u16> = path.as_os_str().encode_wide().collect();
        if path.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "directory path contains a NUL",
            ));
        }
        path.push(0);
        Ok(path)
    }

    let stage = wide(stage)?;
    let output = wide(output)?;
    // Both paths are NUL-terminated and the move disallows replacement.
    if unsafe { MoveFileExW(stage.as_ptr(), output.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn install_directory(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic directory installation is unavailable",
    ))
}
