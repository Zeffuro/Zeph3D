mod metadata;

use std::path::Path;

use anyhow::{Result, ensure};

use crate::{Asset, AssetId, AssetKind, Dependency, Reader, Texture};

pub use metadata::FontMetadata;

const MAX_TYPEFACE_BYTES: usize = 8 * 1024 * 1024;
const SCHEMA_VERSION: u16 = 1;

pub struct FontAsset {
    pub source: Vec<u8>,
    pub atlas: Texture,
}

impl FontAsset {
    pub fn read_source(path: &Path) -> Result<Vec<u8>> {
        crate::read_bounded_file(path, MAX_TYPEFACE_BYTES)
    }

    pub fn decode(asset: &Asset<'_>) -> Result<Self> {
        let (source, atlas) = Self::split_payload(asset)?;
        let atlas = Texture::from_ktx2(atlas.to_vec())?;
        Ok(Self {
            source: source.to_vec(),
            atlas,
        })
    }

    /// Borrows the embedded face without decoding its atlas.
    pub fn source_bytes<'a>(asset: &Asset<'a>) -> Result<&'a [u8]> {
        Self::split_payload(asset).map(|(source, _)| source)
    }

    fn split_payload<'a>(asset: &Asset<'a>) -> Result<(&'a [u8], &'a [u8])> {
        ensure!(
            asset.kind == AssetKind::Font,
            "asset {} is not a font",
            asset.id
        );
        ensure!(
            asset.schema_version == SCHEMA_VERSION,
            "unsupported font asset schema"
        );
        let mut reader = Reader(asset.payload);
        let size = reader.u32()? as usize;
        ensure!(
            (1..=MAX_TYPEFACE_BYTES).contains(&size),
            "font source exceeds the asset size limit"
        );
        let source = reader.take(size)?;
        Ok((source, reader.0))
    }

    pub fn encode(
        id: &AssetId,
        dependencies: &[Dependency],
        source: &[u8],
        atlas: &[u8],
    ) -> Result<Vec<u8>> {
        ensure!(
            id.as_str().starts_with("font/"),
            "font asset ID must start with font/"
        );
        ensure!(
            (1..=MAX_TYPEFACE_BYTES).contains(&source.len()),
            "font source exceeds the asset size limit"
        );
        let mut payload = Vec::with_capacity(4 + source.len() + atlas.len());
        payload.extend((source.len() as u32).to_le_bytes());
        payload.extend(source);
        payload.extend(atlas);
        crate::encode(id, AssetKind::Font, SCHEMA_VERSION, dependencies, &payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_source_bytes_share_decode_boundaries() {
        let id = AssetId::parse("font/fixture").unwrap();
        let encoded = FontAsset::encode(&id, &[], b"face", b"invalid atlas").unwrap();
        let asset = Asset::decode(&encoded).unwrap();
        assert_eq!(FontAsset::source_bytes(&asset).unwrap(), b"face");
        assert!(FontAsset::decode(&asset).is_err());

        for (kind, schema, payload, expected) in [
            (
                AssetKind::Texture,
                SCHEMA_VERSION,
                b"".as_slice(),
                "asset font/fixture is not a font",
            ),
            (AssetKind::Font, 2, b"", "unsupported font asset schema"),
            (AssetKind::Font, SCHEMA_VERSION, b"\x01", "truncated asset"),
            (
                AssetKind::Font,
                SCHEMA_VERSION,
                b"\0\0\0\0",
                "font source exceeds the asset size limit",
            ),
            (
                AssetKind::Font,
                SCHEMA_VERSION,
                b"\x01\0\x80\0",
                "font source exceeds the asset size limit",
            ),
            (
                AssetKind::Font,
                SCHEMA_VERSION,
                b"\x02\0\0\0a",
                "truncated asset",
            ),
        ] {
            let encoded = crate::encode(&id, kind, schema, &[], payload).unwrap();
            let asset = Asset::decode(&encoded).unwrap();
            assert_eq!(
                FontAsset::source_bytes(&asset).unwrap_err().to_string(),
                expected
            );
            assert_eq!(
                FontAsset::decode(&asset).err().unwrap().to_string(),
                expected
            );
        }
    }
}
