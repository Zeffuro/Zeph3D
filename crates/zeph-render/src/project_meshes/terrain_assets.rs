use std::collections::{BTreeMap, btree_map::Entry};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, CookedAssetDir, Texture, is_shared_gltf_texture_id};

use crate::{Project, TerrainSettings};

use super::PendingEntityAssets;

impl PendingEntityAssets {
    pub(crate) fn prepare_terrain_textures<'a>(
        &mut self,
        project: &Project,
        ids: impl Iterator<Item = &'a AssetId>,
        previous: Option<&TerrainSettings>,
    ) -> Result<()> {
        let Some(root) = &project.cooked_asset_root else {
            return Ok(());
        };
        let mut directory = None;
        self.terrain_textures.extend(project.read_terrain_textures(
            ids,
            |id| {
                !previous
                    .is_some_and(|terrain| terrain.texture_ids().any(|existing| existing == id))
            },
            |id| {
                if directory.is_none() {
                    directory = Some(CookedAssetDir::open(root)?);
                }
                directory.as_ref().unwrap().load_texture(id)
            },
        )?);
        Ok(())
    }
}

impl Project {
    pub(crate) fn read_terrain_textures<'a>(
        &self,
        ids: impl Iterator<Item = &'a AssetId>,
        require_file: impl Fn(&AssetId) -> bool,
        mut load: impl FnMut(&AssetId) -> Result<Texture>,
    ) -> Result<BTreeMap<AssetId, Texture>> {
        let mut textures = BTreeMap::new();
        for id in ids {
            let resident = self.textures.get(id);
            // A resident embedded glTF texture still needs a file for export.
            if let Some(texture) = resident
                && !is_shared_gltf_texture_id(id)
                && !require_file(id)
            {
                validate_terrain_texture(id, texture)?;
            } else if let Entry::Vacant(slot) = textures.entry(id.clone()) {
                let texture =
                    load(id).with_context(|| format!("terrain base color texture {id}"))?;
                validate_terrain_texture(id, &texture)?;
                ensure!(
                    resident.is_none_or(|loaded| *loaded == texture),
                    "terrain base color texture {id} differs from its loaded copy"
                );
                slot.insert(texture);
            }
        }
        Ok(textures)
    }
}

pub(crate) fn validate_terrain_texture(id: &AssetId, texture: &Texture) -> Result<()> {
    ensure!(
        texture.srgb(),
        "terrain base color texture {id} must be sRGB"
    );
    Ok(())
}
