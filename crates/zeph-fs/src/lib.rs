use std::{io, path::Path};

mod project;
pub use project::{
    PROJECT_EXTENSION, PROJECT_MANIFEST, is_project_descriptor, project_manifest_path,
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn check_executable_access(file: &std::fs::File, path: &Path) -> io::Result<()> {
    use rustix::fs::{Access, AtFlags, CWD, accessat};
    use std::os::unix::fs::MetadataExt;

    let opened = file.metadata()?;
    let check_entry = || {
        let entry = path.metadata()?;
        if (entry.dev(), entry.ino()) != (opened.dev(), opened.ino()) {
            return Err(io::Error::other(
                "executable path no longer names the opened file",
            ));
        }
        Ok(())
    };
    check_entry()?;
    accessat(CWD, path, Access::EXEC_OK, AtFlags::EACCESS)?;
    check_entry()
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub fn check_executable_access(file: &std::fs::File, _path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    if file.metadata()?.permissions().mode() & 0o111 == 0 {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    Ok(())
}

#[cfg(not(windows))]
pub use rename_no_replace as install_directory;

#[cfg(windows)]
pub fn install_directory(stage: &Path, output: &Path) -> io::Result<()> {
    use std::{
        thread,
        time::{Duration, Instant},
    };

    let deadline = Instant::now() + Duration::from_millis(400);
    loop {
        match rename_no_replace(stage, output) {
            // Windows can briefly retain handles to newly staged files.
            Err(error)
                if matches!(error.raw_os_error(), Some(5 | 32 | 33))
                    && Instant::now() < deadline
                    && output.try_exists().is_ok_and(|exists| !exists) =>
            {
                thread::sleep(Duration::from_millis(20));
            }
            result => return result,
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn rename_no_replace(stage: &Path, output: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    renameat_with(CWD, stage, CWD, output, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut path: Vec<u16> = path.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "rename path contains a NUL",
        ));
    }
    path.push(0);
    Ok(path)
}

#[cfg(windows)]
pub fn rename_no_replace(stage: &Path, output: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let stage = wide(stage)?;
    let output = wide(output)?;
    // Both paths are NUL-terminated and the move disallows replacement.
    if unsafe { MoveFileExW(stage.as_ptr(), output.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn rename_no_replace(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic no-replace rename is unavailable",
    ))
}

/// Atomically exchanges two existing directories. Windows additionally needs an unused
/// scratch name on the same volume.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn exchange_directories(stage: &Path, output: &Path, _scratch: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    renameat_with(CWD, stage, CWD, output, RenameFlags::EXCHANGE).map_err(Into::into)
}

#[cfg(windows)]
pub fn exchange_directories(stage: &Path, output: &Path, scratch: &Path) -> io::Result<()> {
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{CommitTransaction, CreateTransaction, MoveFileTransactedW},
    };

    let stage = wide(stage)?;
    let output = wide(output)?;
    let scratch = wide(scratch)?;
    let transaction = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, null()) };
    if transaction == INVALID_HANDLE_VALUE || transaction.is_null() {
        return Err(io::Error::last_os_error());
    }
    // Closing an uncommitted transaction rolls back every directory move.
    let transaction = unsafe { OwnedHandle::from_raw_handle(transaction) };
    for (from, to) in [(&output, &scratch), (&stage, &output), (&scratch, &stage)] {
        if unsafe {
            MoveFileTransactedW(
                from.as_ptr(),
                to.as_ptr(),
                None,
                null(),
                0,
                transaction.as_raw_handle(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    if unsafe { CommitTransaction(transaction.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn exchange_directories(_: &Path, _: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic directory exchange is unavailable",
    ))
}
