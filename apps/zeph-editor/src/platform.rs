#[cfg(windows)]
pub(crate) fn attach_parent_console() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };

    let output = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if output.is_null() || output == INVALID_HANDLE_VALUE {
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

#[cfg(windows)]
pub(crate) fn startup_error(message: &str) {
    use windows_sys::{
        Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        w,
    };
    let text: Vec<_> = message.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            w!("Zeph3D Editor"),
            MB_OK | MB_ICONERROR,
        )
    };
}

#[cfg(windows)]
pub(crate) fn browse_project() -> anyhow::Result<Option<std::path::PathBuf>> {
    use windows_sys::w;

    browse_file(
        w!("Open Zeph3D project"),
        w!("Zeph3D project\0*.zephproject;*.json\0All files\0*.*\0"),
        None,
    )
}

#[cfg(windows)]
pub(crate) fn browse_project_parent(
    initial_directory: Option<&std::path::Path>,
) -> anyhow::Result<Option<std::path::PathBuf>> {
    browse_folder(
        windows::core::w!("Choose a parent folder for the new project"),
        initial_directory,
    )
}

#[cfg(windows)]
pub(crate) fn browse_export_parent(
    initial_directory: &std::path::Path,
) -> anyhow::Result<Option<std::path::PathBuf>> {
    browse_folder(
        windows::core::w!("Choose a parent folder for the export"),
        Some(initial_directory),
    )
}

#[cfg(windows)]
fn browse_folder(
    title: windows::core::PCWSTR,
    initial_directory: Option<&std::path::Path>,
) -> anyhow::Result<Option<std::path::PathBuf>> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
            FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
        },
    };
    use windows::core::{HRESULT, PCWSTR};
    use windows_sys::Win32::{
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };

    let _apartment = ComApartment::enter()?;
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetTitle(title)?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_PICKFOLDERS
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_NOCHANGEDIR,
        )?;
        if let Some(path) = initial_directory {
            let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            if let Ok(folder) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
            {
                let _ = dialog.SetFolder(&folder);
            }
        }
        let foreground = GetForegroundWindow();
        let owner = (GetWindowThreadProcessId(foreground, std::ptr::null_mut())
            == GetCurrentThreadId())
        .then_some(HWND(foreground));
        match dialog.Show(owner) {
            Ok(()) => {}
            Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        }
        Ok(Some(shell_item_path(&dialog.GetResult()?)?))
    }
}

#[cfg(windows)]
pub(crate) fn browse_asset_intake() -> anyhow::Result<Option<Vec<std::path::PathBuf>>> {
    use windows::Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
            FOS_PATHMUSTEXIST, FileOpenDialog, IFileOpenDialog,
        },
    };
    use windows::core::{HRESULT, w};
    use windows_sys::Win32::{
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };

    let _apartment = ComApartment::enter()?;
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetTitle(w!("Import asset files"))?;
        dialog.SetOkButtonLabel(w!("Import"))?;
        dialog.SetOptions(
            dialog.GetOptions()?
                | FOS_ALLOWMULTISELECT
                | FOS_FILEMUSTEXIST
                | FOS_FORCEFILESYSTEM
                | FOS_NOCHANGEDIR
                | FOS_PATHMUSTEXIST,
        )?;
        let foreground = GetForegroundWindow();
        let owner = (GetWindowThreadProcessId(foreground, std::ptr::null_mut())
            == GetCurrentThreadId())
        .then_some(HWND(foreground));
        match dialog.Show(owner) {
            Ok(()) => {}
            Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        }
        let items = dialog.GetResults()?;
        let paths = (0..items.GetCount()?)
            .map(|index| shell_item_path(&items.GetItemAt(index)?))
            .collect::<anyhow::Result<_>>()?;
        Ok(Some(paths))
    }
}

#[cfg(windows)]
fn shell_item_path(
    item: &windows::Win32::UI::Shell::IShellItem,
) -> anyhow::Result<std::path::PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::SIGDN_FILESYSPATH};

    unsafe {
        let value = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = OsString::from_wide(value.as_wide()).into();
        CoTaskMemFree(Some(value.0.cast()));
        Ok(path)
    }
}

#[cfg(windows)]
pub(crate) fn open_document(path: &std::path::Path) -> anyhow::Result<()> {
    use windows::Win32::{
        Foundation::ERROR_CANCELLED,
        UI::{
            Shell::{
                OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO, SE_ERR_NOASSOC, SHOpenWithDialog,
                ShellExecuteW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    };
    use windows::core::{HRESULT, PCWSTR, w};

    let _apartment = ComApartment::enter()?;
    let name = shell_filename(path);
    let file = PCWSTR(name.as_ptr());
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            file,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    }
    .0 as usize;
    if result == SE_ERR_NOASSOC as usize {
        let info = OPENASINFO {
            pcszFile: file,
            pcszClass: PCWSTR::null(),
            oaifInFlags: OAIF_EXEC | OAIF_ALLOW_REGISTRATION,
        };
        return match unsafe { SHOpenWithDialog(None, &info) } {
            Ok(()) => Ok(()),
            Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(()),
            Err(error) => Err(error.into()),
        };
    }
    anyhow::ensure!(
        result > 32,
        "Windows could not open {} ({result})",
        path.display()
    );
    Ok(())
}

#[cfg(windows)]
fn shell_filename(path: &std::path::Path) -> Vec<u16> {
    use std::{
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };

    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // The Windows shell uses DOS paths for files returned by canonicalize.
    match path.components().next() {
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_)) => {
            name[4..].to_vec()
        }
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimUNC(..)) => {
            [u16::from(b'\\'); 2]
                .into_iter()
                .chain(name[8..].iter().copied())
                .collect()
        }
        _ => name,
    }
}

#[cfg(not(windows))]
pub(crate) fn open_document(path: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::process::{Command, Stdio};

    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(opener)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Launch {opener} for {}", path.display()))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(windows)]
pub(crate) fn browse_asset_source(
    root: &std::path::Path,
) -> anyhow::Result<Option<std::path::PathBuf>> {
    use windows_sys::w;

    let source = root.join("source");
    browse_file(
        w!("Choose a project asset source"),
        w!(
            "Asset sources\0*.gltf;*.glb;*.png;*.jpg;*.jpeg;*.ktx2;*.json;*.hdr;*.ttf;*.otf\0Texture sources\0*.png;*.jpg;*.jpeg;*.ktx2\0All files\0*.*\0"
        ),
        Some(if source.is_dir() { &source } else { root }),
    )
}

#[cfg(windows)]
pub(crate) fn browse_clip_source(
    root: &std::path::Path,
) -> anyhow::Result<Option<std::path::PathBuf>> {
    use windows_sys::w;
    browse_file(
        w!("Choose external animation clips"),
        w!("Animation sources\0*.gltf;*.glb;*.zasset\0"),
        Some(root),
    )
}

#[cfg(windows)]
pub(crate) fn browse_branding_icon(root: &std::path::Path) -> anyhow::Result<Option<String>> {
    use anyhow::Context;
    use windows_sys::w;

    let assets = root.join("assets");
    let initial = if assets.is_dir() { &assets } else { root };
    let Some(file) = browse_file(
        w!("Choose a game icon"),
        w!("PNG images\0*.png\0"),
        Some(initial),
    )?
    else {
        return Ok(None);
    };
    let file = file.canonicalize()?;
    let project = root.canonicalize()?;
    let relative = file
        .strip_prefix(project)
        .context("Choose a PNG under the project's assets folder")?;
    let path = relative
        .to_str()
        .context("The icon path must be valid Unicode")?
        .replace('\\', "/");
    let branding = zeph_render::ProjectBranding {
        icon: Some(path.clone()),
        ..Default::default()
    };
    branding.validate()?;
    Ok(Some(path))
}

#[cfg(windows)]
fn browse_file(
    title: windows_sys::core::PCWSTR,
    filter: windows_sys::core::PCWSTR,
    initial_directory: Option<&std::path::Path>,
) -> anyhow::Result<Option<std::path::PathBuf>> {
    use std::{
        ffi::OsString,
        os::windows::ffi::{OsStrExt, OsStringExt},
    };
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let initial_directory = initial_directory.map(|path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    });
    let mut name = vec![0_u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter,
        nFilterIndex: 1,
        lpstrFile: name.as_mut_ptr(),
        nMaxFile: name.len() as u32,
        lpstrTitle: title,
        lpstrInitialDir: initial_directory
            .as_ref()
            .map_or(std::ptr::null(), |path| path.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        let error = unsafe { CommDlgExtendedError() };
        anyhow::ensure!(error == 0, "Windows file chooser failed ({error:#x})");
        return Ok(None);
    }
    let length = name
        .iter()
        .position(|&value| value == 0)
        .unwrap_or(name.len());
    Ok(Some(OsString::from_wide(&name[..length]).into()))
}
#[cfg(windows)]
struct ComApartment;

#[cfg(windows)]
impl ComApartment {
    fn enter() -> anyhow::Result<Self> {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
        };
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        }
        Ok(Self)
    }
}

#[cfg(windows)]
impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
}

#[cfg(all(test, windows))]
#[test]
fn shell_document_names_preserve_unicode_and_network_paths() {
    use std::path::Path;

    for (resolved, expected) in [
        (r"\\?\F:\Zeph Tests\écho.luau", r"F:\Zeph Tests\écho.luau"),
        (
            r"\\?\UNC\server\share\file.luau",
            r"\\server\share\file.luau",
        ),
    ] {
        let actual = shell_filename(Path::new(resolved));
        assert_eq!(
            actual,
            expected.encode_utf16().chain([0]).collect::<Vec<_>>()
        );
    }
}
