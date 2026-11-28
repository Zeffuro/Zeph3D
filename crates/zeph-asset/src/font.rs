use std::path::Path;

use anyhow::{Result, ensure};

use crate::{Asset, AssetId, AssetKind, Dependency, Reader, Texture};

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
        let source = reader.take(size)?.to_vec();
        let atlas = Texture::from_ktx2(reader.0.to_vec())?;
        Ok(Self { source, atlas })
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
