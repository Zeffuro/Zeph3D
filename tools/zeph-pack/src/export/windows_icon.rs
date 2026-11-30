use std::{
    fs::File,
    io::{Error, Read, Seek, SeekFrom},
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::null_mut,
};

use anyhow::{Context, Result, ensure};
use windows_sys::Win32::{
    Foundation::{ERROR_RESOURCE_TYPE_NOT_FOUND, FreeLibrary, HANDLE, HMODULE},
    System::LibraryLoader::{
        BeginUpdateResourceW, EndUpdateResourceW, EnumResourceLanguagesW, EnumResourceNamesW,
        LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW, UpdateResourceW,
    },
};
use zeph_render::BrandingIcon;

const ICON: u16 = 3;
const GROUP_ICON: u16 = 14;
const SIZES: [u16; 6] = [16, 32, 48, 64, 128, 256];

pub(super) fn replace(path: &Path, icon: &BrandingIcon) -> Result<()> {
    check_unsigned(path)?;
    let filename: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let (name, languages, ids) = resources(&filename)?;
    let mut entries = Vec::with_capacity(SIZES.len());
    let mut group = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    let mut unused = (1..=u16::MAX).rev().filter(|id| !ids.contains(id));
    for size in SIZES {
        let id = unused.next().context("No free icon resource IDs")?;
        let image = bitmap(icon, usize::from(size));
        group.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((image.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
        entries.push((id, image));
    }

    let handle = unsafe { BeginUpdateResourceW(filename.as_ptr(), 0) };
    if handle.is_null() {
        return Err(Error::last_os_error()).context("Open staged player resource update");
    }
    let mut edit = ResourceEdit(Some(handle));
    for language in languages {
        for (id, image) in &entries {
            edit.write(ICON, ordinal(*id), language, image)?;
        }
        edit.write(GROUP_ICON, name.as_ptr(), language, &group)?;
    }
    edit.commit()
}

enum Name {
    Id(u16),
    Text(Vec<u16>),
}

impl Name {
    fn as_ptr(&self) -> *const u16 {
        match self {
            Self::Id(id) => ordinal(*id),
            Self::Text(name) => name.as_ptr(),
        }
    }
}

fn ordinal(value: u16) -> *const u16 {
    usize::from(value) as *const u16
}

fn resources(filename: &[u16]) -> Result<(Name, Vec<u16>, Vec<u16>)> {
    let module = unsafe {
        LoadLibraryExW(
            filename.as_ptr(),
            null_mut(),
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        )
    };
    if module.is_null() {
        return Err(Error::last_os_error()).context("Read staged player resources");
    }
    let module = ResourceModule(module);
    let mut groups = names(module.0, GROUP_ICON)?.into_iter();
    let (name, languages) = if let Some(name) = groups.next() {
        let mut languages = Vec::new();
        let result = unsafe {
            EnumResourceLanguagesW(
                module.0,
                ordinal(GROUP_ICON),
                name.as_ptr(),
                Some(language),
                (&mut languages as *mut Vec<u16>) as isize,
            )
        };
        if result == 0 {
            return Err(Error::last_os_error()).context("Read player icon languages");
        }
        (name, languages)
    } else {
        (Name::Id(1), vec![0])
    };
    let ids = names(module.0, ICON)?
        .into_iter()
        .filter_map(|name| match name {
            Name::Id(id) => Some(id),
            Name::Text(_) => None,
        })
        .collect();
    Ok((name, languages, ids))
}

struct ResourceModule(HMODULE);

impl Drop for ResourceModule {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

fn names(module: HMODULE, kind: u16) -> Result<Vec<Name>> {
    let mut names = Vec::new();
    let result = unsafe {
        EnumResourceNamesW(
            module,
            ordinal(kind),
            Some(name),
            (&mut names as *mut Vec<Name>) as isize,
        )
    };
    if result == 0 {
        let error = Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_RESOURCE_TYPE_NOT_FOUND as i32) {
            return Err(error).context("Enumerate player icon resources");
        }
    }
    Ok(names)
}

unsafe extern "system" fn name(_: HMODULE, _: *const u16, value: *const u16, data: isize) -> i32 {
    let names = unsafe { &mut *(data as *mut Vec<Name>) };
    if value as usize <= u16::MAX as usize {
        names.push(Name::Id(value as usize as u16));
    } else {
        let mut len = 0;
        while unsafe { *value.add(len) } != 0 {
            len += 1;
        }
        names.push(Name::Text(
            unsafe { std::slice::from_raw_parts(value, len + 1) }.to_vec(),
        ));
    }
    1
}

unsafe extern "system" fn language(
    _: HMODULE,
    _: *const u16,
    _: *const u16,
    value: u16,
    data: isize,
) -> i32 {
    unsafe { &mut *(data as *mut Vec<u16>) }.push(value);
    1
}

struct ResourceEdit(Option<HANDLE>);

impl ResourceEdit {
    fn write(&self, kind: u16, name: *const u16, language: u16, data: &[u8]) -> Result<()> {
        if unsafe {
            UpdateResourceW(
                self.0.expect("open resource edit"),
                ordinal(kind),
                name,
                language,
                data.as_ptr().cast(),
                data.len() as u32,
            )
        } == 0
        {
            return Err(Error::last_os_error()).context("Write player icon resource");
        }
        Ok(())
    }

    fn commit(&mut self) -> Result<()> {
        if unsafe { EndUpdateResourceW(self.0.take().expect("open resource edit"), 0) } == 0 {
            return Err(Error::last_os_error()).context("Commit player icon resources");
        }
        Ok(())
    }
}

impl Drop for ResourceEdit {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            unsafe {
                EndUpdateResourceW(handle, 1);
            }
        }
    }
}

fn bitmap(icon: &BrandingIcon, size: usize) -> Vec<u8> {
    let source = icon.size as usize;
    let mask_stride = size.div_ceil(32) * 4;
    let pixels = size * size * 4;
    let mut image = vec![0; 40 + pixels + size * mask_stride];
    image[0..4].copy_from_slice(&40_u32.to_le_bytes());
    image[4..8].copy_from_slice(&(size as u32).to_le_bytes());
    image[8..12].copy_from_slice(&(2 * size as u32).to_le_bytes());
    image[12..16].copy_from_slice(&[1, 0, 32, 0]);
    image[20..24].copy_from_slice(&(pixels as u32).to_le_bytes());
    for row in 0..size {
        let y = ((2 * (size - row - 1) + 1) * source) / (2 * size);
        for col in 0..size {
            let x = ((2 * col + 1) * source) / (2 * size);
            let pixel = (y * source + x) * 4;
            let rgba = &icon.rgba[pixel..pixel + 4];
            let target = 40 + (row * size + col) * 4;
            image[target..target + 4].copy_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
            if rgba[3] == 0 {
                image[40 + pixels + row * mask_stride + col / 8] |= 0x80 >> (col % 8);
            }
        }
    }
    image
}

fn check_unsigned(path: &Path) -> Result<()> {
    let mut file = File::open(path)?;
    let mut dos = [0_u8; 64];
    file.read_exact(&mut dos)
        .context("Read Windows executable header")?;
    ensure!(
        &dos[..2] == b"MZ",
        "A Windows game icon needs a PE player executable"
    );
    let pe = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    file.seek(SeekFrom::Start(u64::from(pe)))?;
    let mut coff = [0_u8; 24];
    file.read_exact(&mut coff)?;
    ensure!(&coff[..4] == b"PE\0\0", "Invalid PE player header");
    let mut optional = vec![0_u8; u16::from_le_bytes([coff[20], coff[21]]) as usize];
    file.read_exact(&mut optional)?;
    let directory = match optional.get(..2) {
        Some([0x0b, 0x01]) => 96,
        Some([0x0b, 0x02]) => 112,
        _ => anyhow::bail!("Unsupported PE player header"),
    };
    // Data directory 4 describes the Authenticode certificate table.
    if let Some(entry) = optional.get(directory + 32..directory + 40) {
        ensure!(
            entry.iter().all(|byte| *byte == 0),
            "Choose an unsigned player to embed a custom game icon"
        );
    }
    Ok(())
}
