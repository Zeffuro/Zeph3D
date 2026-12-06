use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr};

use anyhow::{Context, Result};
use windows::{
    Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_SIMULATIONS_NONE, DWriteCreateFactory,
        IDWriteFactory, IDWriteFont, IDWriteLocalFontFileLoader, IDWriteLocalizedStrings,
    },
    core::{BOOL, Interface, w},
};

use super::{Face, supported};

pub(super) fn enumerate() -> Result<Vec<Face>> {
    let collection = unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut collection = None;
        factory.GetSystemFontCollection(&mut collection, false)?;
        collection.context("DirectWrite did not return system fonts")?
    };
    let mut faces = Vec::new();
    for index in 0..unsafe { collection.GetFontFamilyCount() } {
        let family = unsafe { collection.GetFontFamily(index)? };
        let name = text(&unsafe { family.GetFamilyNames()? })?;
        for index in 0..unsafe { family.GetFontCount() } {
            let font = unsafe { family.GetFont(index)? };
            if unsafe { font.GetSimulations() } != DWRITE_FONT_SIMULATIONS_NONE {
                continue;
            }
            if let Ok((path, index)) = file(&font)
                && supported(&path)
            {
                faces.push(Face {
                    family: name.clone(),
                    style: text(&unsafe { font.GetFaceNames()? })?,
                    path,
                    index,
                });
            }
        }
    }
    Ok(faces)
}

fn text(names: &IDWriteLocalizedStrings) -> Result<String> {
    unsafe {
        let mut index = 0;
        let mut found = BOOL(0);
        names.FindLocaleName(w!("en-us"), &mut index, &mut found)?;
        if !found.as_bool() {
            index = 0;
        }
        let length = names.GetStringLength(index)? as usize;
        let mut buffer = vec![0; length + 1];
        names.GetString(index, &mut buffer)?;
        Ok(String::from_utf16_lossy(&buffer[..length]))
    }
}

fn file(font: &IDWriteFont) -> Result<(PathBuf, u32)> {
    unsafe {
        let face = font.CreateFontFace()?;
        let mut count = 0;
        face.GetFiles(&mut count, None)?;
        anyhow::ensure!(count == 1, "Font requires multiple files");
        let mut font_file = None;
        face.GetFiles(&mut count, Some(&mut font_file))?;
        let font_file = font_file.context("Font face has no local file")?;
        let loader: IDWriteLocalFontFileLoader = font_file.GetLoader()?.cast()?;
        let mut key = ptr::null_mut();
        let mut size = 0;
        font_file.GetReferenceKey(&mut key, &mut size)?;
        let length = loader.GetFilePathLengthFromKey(key, size)? as usize;
        let mut path = vec![0; length + 1];
        loader.GetFilePathFromKey(key, size, &mut path)?;
        Ok((
            PathBuf::from(OsString::from_wide(&path[..length])),
            face.GetIndex(),
        ))
    }
}
