use std::{
    ffi::{CStr, OsStr, c_void},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    ptr,
};

use anyhow::{Context, Result};

use super::{Face, supported};

type CfRef = *const c_void;
const UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFGetTypeID(value: CfRef) -> usize;
    fn CFRelease(value: CfRef);
    fn CFArrayGetCount(array: CfRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CfRef, index: isize) -> CfRef;
    fn CFStringGetLength(string: CfRef) -> isize;
    fn CFStringGetTypeID() -> usize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(
        string: CfRef,
        buffer: *mut std::ffi::c_char,
        size: isize,
        encoding: u32,
    ) -> u8;
    fn CFURLGetTypeID() -> usize;
    fn CFURLCreateWithString(allocator: CfRef, string: CfRef, base: CfRef) -> CfRef;
    fn CFURLGetFileSystemRepresentation(
        url: CfRef,
        resolve: u8,
        buffer: *mut u8,
        size: isize,
    ) -> u8;
}

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerCopyAvailableFontURLs() -> CfRef;
    fn CTFontManagerCreateFontDescriptorsFromURL(url: CfRef) -> CfRef;
    fn CTFontDescriptorCopyAttribute(descriptor: CfRef, attribute: CfRef) -> CfRef;
    static kCTFontFamilyNameAttribute: CfRef;
    static kCTFontStyleNameAttribute: CfRef;
    static kCTFontNameAttribute: CfRef;
}

struct Owned(CfRef);

impl Owned {
    fn new(value: CfRef) -> Option<Self> {
        (!value.is_null()).then_some(Self(value))
    }

    fn items(&self) -> impl Iterator<Item = CfRef> + '_ {
        let count = unsafe { CFArrayGetCount(self.0) };
        (0..count).map(|index| unsafe { CFArrayGetValueAtIndex(self.0, index) })
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub(super) fn enumerate() -> Result<Vec<Face>> {
    let urls = Owned::new(unsafe { CTFontManagerCopyAvailableFontURLs() })
        .context("Core Text did not return system fonts")?;
    let mut faces = Vec::new();
    for value in urls.items().filter(|value| !value.is_null()) {
        let kind = unsafe { CFGetTypeID(value) };
        let converted;
        let url = if kind == unsafe { CFURLGetTypeID() } {
            value
        } else if kind == unsafe { CFStringGetTypeID() } {
            converted =
                Owned::new(unsafe { CFURLCreateWithString(ptr::null(), value, ptr::null()) });
            let Some(url) = converted.as_ref() else {
                continue;
            };
            url.0
        } else {
            continue;
        };
        let Some(path) = local_path(url).filter(|path| supported(path)) else {
            continue;
        };
        let Some(descriptors) =
            Owned::new(unsafe { CTFontManagerCreateFontDescriptorsFromURL(url) })
        else {
            continue;
        };
        let collection = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ttc") || ext.eq_ignore_ascii_case("otc"));
        let font = collection
            .then(|| super::super::read_font_file(&path).ok())
            .flatten();
        for descriptor in descriptors.items().filter(|value| !value.is_null()) {
            let Some(family) = attribute(descriptor, unsafe { kCTFontFamilyNameAttribute }) else {
                continue;
            };
            let style = attribute(descriptor, unsafe { kCTFontStyleNameAttribute })
                .unwrap_or_else(|| "Regular".into());
            let index = if collection {
                let Some(index) = font
                    .as_deref()
                    .zip(attribute(descriptor, unsafe { kCTFontNameAttribute }))
                    .and_then(|(bytes, name)| find_collection_face(bytes, &name))
                else {
                    continue;
                };
                index
            } else {
                0
            };
            faces.push(Face {
                family,
                style,
                path: path.clone(),
                index,
            });
        }
    }
    Ok(faces)
}

fn local_path(url: CfRef) -> Option<PathBuf> {
    let mut bytes = vec![0; 4096];
    if unsafe { CFURLGetFileSystemRepresentation(url, 1, bytes.as_mut_ptr(), bytes.len() as isize) }
        == 0
    {
        return None;
    }
    let bytes = CStr::from_bytes_until_nul(&bytes).ok()?.to_bytes();
    Some(PathBuf::from(OsStr::from_bytes(bytes)))
}

fn attribute(descriptor: CfRef, key: CfRef) -> Option<String> {
    let value = Owned::new(unsafe { CTFontDescriptorCopyAttribute(descriptor, key) })?;
    let length = unsafe {
        if CFGetTypeID(value.0) != CFStringGetTypeID() {
            return None;
        }
        CFStringGetMaximumSizeForEncoding(CFStringGetLength(value.0), UTF8).checked_add(1)?
    };
    let mut buffer = vec![0; usize::try_from(length).ok()?];
    if unsafe { CFStringGetCString(value.0, buffer.as_mut_ptr().cast(), length, UTF8) } == 0 {
        return None;
    }
    Some(
        CStr::from_bytes_until_nul(&buffer)
            .ok()?
            .to_string_lossy()
            .into_owned(),
    )
}

fn find_collection_face(bytes: &[u8], post_script: &str) -> Option<u32> {
    (0..ttf_parser::fonts_in_collection(bytes)?).find(|&index| {
        ttf_parser::Face::parse(bytes, index).is_ok_and(|face| {
            face.names()
                .into_iter()
                .filter(|name| name.name_id == ttf_parser::name_id::POST_SCRIPT_NAME)
                .any(|name| name.to_string().is_some_and(|name| name == post_script))
        })
    })
}
