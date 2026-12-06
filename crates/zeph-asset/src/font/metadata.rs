use ttf_parser::{Face, PlatformId, name::Name, name_id};

use super::MAX_TYPEFACE_BYTES;

const MAX_NAME_BYTES: usize = 16 * 1024;
const MAX_NAME_DECODE_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FontMetadata {
    pub family: Option<String>,
    pub copyright: Option<String>,
    pub license: Option<String>,
    pub license_url: Option<String>,
}

impl FontMetadata {
    /// Reads the declared OpenType names from face zero.
    pub fn from_bytes(source: &[u8]) -> Option<Self> {
        if source.len() > MAX_TYPEFACE_BYTES {
            return None;
        }
        let face = Face::parse(source, 0).ok()?;
        let names = face.names();
        let mut family = None;
        let mut copyright = None;
        let mut license = None;
        let mut license_url = None;
        let mut remaining = MAX_NAME_DECODE_BYTES;

        for name in (0..names.len()).filter_map(|index| names.get(index)) {
            let field = match name.name_id {
                name_id::FAMILY | name_id::TYPOGRAPHIC_FAMILY => &mut family,
                name_id::COPYRIGHT_NOTICE => &mut copyright,
                name_id::LICENSE => &mut license,
                name_id::LICENSE_URL => &mut license_url,
                _ => continue,
            };
            let Some(rank) = name_rank(name) else {
                continue;
            };
            if field.as_ref().is_some_and(|(best, _)| *best <= rank)
                || !(1..=MAX_NAME_BYTES.min(remaining)).contains(&name.name.len())
            {
                continue;
            }
            remaining -= name.name.len();
            if let Some(text) = decode_name(name.name) {
                *field = Some((rank, text));
            }
        }

        if family.is_none() && copyright.is_none() && license.is_none() && license_url.is_none() {
            return None;
        }
        Some(Self {
            family: family.map(|(_, text)| text),
            copyright: copyright.map(|(_, text)| text),
            license: license.map(|(_, text)| text),
            license_url: license_url.map(|(_, text)| text),
        })
    }
}

fn name_rank(name: Name<'_>) -> Option<(bool, u8)> {
    let locale = match (name.platform_id, name.encoding_id) {
        // Windows encodings 1 and 10 both store names as UTF-16BE.
        (PlatformId::Windows, 1 | 10) if name.language_id & 0x03ff == 9 => 0,
        (PlatformId::Unicode, _) => 1,
        (PlatformId::Windows, 0 | 1 | 10) => 2,
        _ => return None,
    };
    Some((name.name_id == name_id::FAMILY, locale))
}

fn decode_name(bytes: &[u8]) -> Option<String> {
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let units = pairs.iter().copied().map(u16::from_be_bytes);
    let mut text = String::new();
    for character in char::decode_utf16(units) {
        let character = character.ok()?;
        if (!character.is_control()
            && !matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            || matches!(character, '\n' | '\r' | '\t')
        {
            text.push(character);
        }
    }
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_metadata_matches_shipped_atkinson_names() {
        let source =
            include_bytes!("../../../../apps/zeph-editor/fonts/AtkinsonHyperlegible-Regular.ttf");
        assert_eq!(
            FontMetadata::from_bytes(source),
            Some(FontMetadata {
                family: Some("Atkinson Hyperlegible".into()),
                copyright: Some("Copyright 2020 Braille Institute of America, Inc.".into()),
                license: Some(
                    concat!(
                        "This Font Software is licensed under the SIL Open Font License, Version 1.1. ",
                        "This license is available with a FAQ at: https://scripts.sil.org/OFL"
                    )
                    .into()
                ),
                license_url: Some("https://scripts.sil.org/OFL".into()),
            })
        );
        assert_eq!(FontMetadata::from_bytes(&source[..12]), None);
        assert_eq!(FontMetadata::from_bytes(b"not a font"), None);
    }
}
