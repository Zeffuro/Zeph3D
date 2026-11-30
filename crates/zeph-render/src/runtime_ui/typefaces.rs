use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{Asset, AssetId, ContentHash, CookedAssetDir, FontAsset, Texture, read_file};
use zeph_text::Typeface;
use zeph_ui::Document;

use crate::Project;

pub(crate) struct LoadedTypeface {
    pub layout: Arc<Typeface>,
    pub atlas: Texture,
    pub(crate) hash: ContentHash,
}

impl std::fmt::Debug for LoadedTypeface {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("LoadedTypeface")
            .field("dimensions", &self.atlas.dimensions())
            .finish_non_exhaustive()
    }
}

impl Project {
    pub(crate) fn ui_typeface_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.runtime_ui_asset_ids()
            .filter_map(|id| self.runtime_ui(id))
            .flat_map(Document::typefaces)
    }

    pub(crate) fn read_ui_typefaces<'a>(
        &self,
        directory: &CookedAssetDir,
        ids: impl Iterator<Item = &'a AssetId>,
    ) -> Result<HashMap<AssetId, Arc<LoadedTypeface>>> {
        let mut typefaces = HashMap::new();
        for id in ids {
            if let Entry::Vacant(slot) = typefaces.entry(id.clone()) {
                slot.insert(read_typeface(directory, id, self.ui_typefaces.get(id))?);
            }
        }
        Ok(typefaces)
    }
}

pub(crate) fn read_typeface(
    directory: &CookedAssetDir,
    id: &AssetId,
    known: Option<&Arc<LoadedTypeface>>,
) -> Result<Arc<LoadedTypeface>> {
    let path = directory
        .require(id)
        .with_context(|| format!("UI typeface {id}"))?;
    let bytes = read_file(&path)?;
    let asset = Asset::decode(&bytes).with_context(|| format!("UI typeface {id}"))?;
    ensure!(asset.id == *id, "UI typeface {id} contains {}", asset.id);
    if let Some(known) = known {
        ensure!(
            known.hash == asset.hash,
            "UI typeface {id} changed on disk. Reopen the project to use the new font"
        );
        return Ok(Arc::clone(known));
    }
    let FontAsset { source, atlas } = FontAsset::decode(&asset)?;
    let layout = Typeface::from_bytes(source)?;
    ensure!(
        atlas.dimensions() == layout.dimensions(),
        "UI typeface {id} atlas dimensions do not match its font data"
    );
    Ok(Arc::new(LoadedTypeface {
        layout: Arc::new(layout),
        atlas,
        hash: asset.hash,
    }))
}
