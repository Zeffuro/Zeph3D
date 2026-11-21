use std::{
    env::consts::{DLL_EXTENSION, DLL_PREFIX, DLL_SUFFIX},
    fmt,
    fs::File,
    io::{self, Read},
    mem::size_of,
    path::{Path, PathBuf},
};

use libloading::Library;
use tempfile::TempDir;

use crate::{
    ABI_VERSION, ApiV1, Command, Destroy, Error, Input, MAX_COMMANDS, MAX_STATE_BYTES, MOVE,
    MOVE_CAPABILITY, QUERY_SYMBOL, Query, Restore, STATUS_OK, Save, Step,
};

const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
const TABLE_BYTES: u32 = size_of::<ApiV1>() as u32;

pub(super) struct Module {
    instance: u64,
    destroy: Destroy,
    step: Step,
    save: Save,
    restore: Restore,
    // Drop the library before its staged file, which remains locked on Windows.
    _library: Library,
    _directory: TempDir,
    image: PathBuf,
}

impl Module {
    pub(super) unsafe fn load(source: &Path) -> Result<Self, Error> {
        let (directory, image) = stage(source)?;
        let library = unsafe { open_library(&image) }
            .map_err(|error| load_error("load gameplay image", error))?;
        let mut table = ApiV1::default();
        {
            let query = unsafe { library.get::<Query>(QUERY_SYMBOL) }
                .map_err(|_| Error::Abi("missing zeph_gameplay_query"))?;
            if unsafe { query(ABI_VERSION, &mut table, TABLE_BYTES) } != STATUS_OK {
                return Err(Error::Abi("module rejected host version"));
            }
        }
        if table.version != ABI_VERSION {
            return Err(Error::Abi("table version does not match host"));
        }
        if table.size != TABLE_BYTES {
            return Err(Error::Abi("unexpected table size"));
        }
        if table.capabilities != MOVE_CAPABILITY {
            return Err(Error::Abi("unsupported capability set"));
        }
        let (Some(create), Some(destroy), Some(step), Some(save), Some(restore)) = (
            table.create,
            table.destroy,
            table.step,
            table.save,
            table.restore,
        ) else {
            return Err(Error::Abi("missing required operation"));
        };
        let mut instance = 0;
        module_status("create", unsafe { create(&mut instance) })?;
        if instance == 0 {
            return Err(Error::Abi("create returned an empty handle"));
        }
        Ok(Self {
            instance,
            destroy,
            step,
            save,
            restore,
            _library: library,
            _directory: directory,
            image,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.image
    }

    pub(super) fn step(
        &mut self,
        input: Input,
        batch: &mut [Command; MAX_COMMANDS],
    ) -> Result<usize, Error> {
        batch.fill(Command::default());
        let mut count = 0;
        module_status("step", unsafe {
            (self.step)(
                self.instance,
                input,
                batch.as_mut_ptr(),
                MAX_COMMANDS as u32,
                &mut count,
            )
        })?;
        let count = count as usize;
        let commands = batch.get(..count).ok_or(Error::BadCommand {
            index: count,
            reason: "output count exceeded batch capacity",
        })?;
        for (index, command) in commands.iter().enumerate() {
            let reason = if command.op != MOVE {
                "unknown operation"
            } else if command.entity != input.actor {
                "unknown actor handle"
            } else if !command
                .position
                .iter()
                .all(|value| (-100.0..=100.0).contains(value))
            {
                "position outside supported bounds"
            } else {
                continue;
            };
            return Err(Error::BadCommand { index, reason });
        }
        Ok(count)
    }

    pub(super) fn snapshot(&mut self) -> Result<Vec<u8>, Error> {
        let mut bytes = vec![0; MAX_STATE_BYTES];
        let mut count = 0;
        module_status("save", unsafe {
            (self.save)(
                self.instance,
                bytes.as_mut_ptr(),
                MAX_STATE_BYTES as u32,
                &mut count,
            )
        })?;
        if count as usize > bytes.len() {
            return Err(Error::BadState);
        }
        bytes.truncate(count as usize);
        Ok(bytes)
    }

    pub(super) fn restore(&mut self, snapshot: &[u8]) -> Result<(), Error> {
        module_status("restore", unsafe {
            (self.restore)(self.instance, snapshot.as_ptr(), snapshot.len() as u32)
        })
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        unsafe { (self.destroy)(self.instance) };
    }
}

fn stage(source: &Path) -> Result<(TempDir, PathBuf), Error> {
    if source
        .extension()
        .is_none_or(|ext| !ext.eq_ignore_ascii_case(DLL_EXTENSION))
    {
        return Err(load_error(
            "stage gameplay image",
            format_args!("expected .{DLL_EXTENSION}"),
        ));
    }
    if source.metadata().is_ok_and(|metadata| !metadata.is_file()) {
        return Err(load_error(
            "stage gameplay image",
            "expected a regular file",
        ));
    }
    let mut file = File::open(source).map_err(|error| {
        load_error(
            "open gameplay source",
            format_args!("{}: {error}", source.display()),
        )
    })?;
    let original = file
        .metadata()
        .map_err(|error| load_error("inspect gameplay source", error))?;
    if !original.is_file() || original.len() == 0 || original.len() > MAX_IMAGE_BYTES {
        return Err(load_error(
            "stage gameplay image",
            "invalid gameplay image size or file type",
        ));
    }
    let directory = tempfile::Builder::new()
        .prefix("zeph-gameplay-")
        .tempdir()
        .map_err(|error| load_error("create gameplay staging directory", error))?;
    let image = directory
        .path()
        .join(format!("{DLL_PREFIX}gameplay{DLL_SUFFIX}"));
    let mut output =
        File::create_new(&image).map_err(|error| load_error("create gameplay image", error))?;
    let copied = io::copy(&mut (&mut file).take(MAX_IMAGE_BYTES + 1), &mut output)
        .map_err(|error| load_error("copy gameplay image", error))?;
    let current = file
        .metadata()
        .map_err(|error| load_error("inspect gameplay source", error))?;
    if copied != original.len()
        || current.len() != original.len()
        || current.modified().ok() != original.modified().ok()
    {
        return Err(load_error(
            "stage gameplay image",
            "source changed during copy",
        ));
    }
    drop(output);
    Ok((directory, image))
}

fn module_status(operation: &'static str, status: i32) -> Result<(), Error> {
    if status == STATUS_OK {
        Ok(())
    } else {
        Err(Error::Module { operation, status })
    }
}

fn load_error(operation: &'static str, detail: impl fmt::Display) -> Error {
    Error::Load {
        operation,
        detail: detail.to_string(),
    }
}

#[cfg(windows)]
unsafe fn open_library(path: &Path) -> Result<Library, libloading::Error> {
    use libloading::os::windows::{
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library as WindowsLibrary,
    };
    unsafe {
        WindowsLibrary::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .map(Into::into)
}

#[cfg(unix)]
unsafe fn open_library(path: &Path) -> Result<Library, libloading::Error> {
    use libloading::os::unix::{Library as UnixLibrary, RTLD_LOCAL, RTLD_NOW};
    unsafe { UnixLibrary::open(Some(path), RTLD_NOW | RTLD_LOCAL) }.map(Into::into)
}
