use std::collections::{BTreeMap, btree_map::Entry};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, CookedAssetDir, Texture, is_shared_gltf_texture_id};

use crate::{Entity, PrefabLibrary, Project, Scene};

use super::PendingEntityAssets;

impl Scene {
    pub fn supports_entity_sprites(&self) -> bool {
        self.entities().is_some() && !self.source_mesh_coordinates
    }
}

impl PendingEntityAssets {
    pub(crate) fn prepare_sprites<'a>(
        &mut self,
        project: &Project,
        ids: impl Iterator<Item = &'a AssetId>,
    ) -> Result<()> {
        let Some(root) = &project.cooked_asset_root else {
            return Ok(());
        };
        let mut missing = ids
            .filter(|&id| !self.sprites.contains_key(id) && needs_file(project, id))
            .peekable();
        if missing.peek().is_some() {
            let textures = project.read_sprite_textures(&CookedAssetDir::open(root)?, missing)?;
            self.sprites.extend(textures);
        }
        Ok(())
    }
}

impl Project {
    pub(crate) fn validate_prefab_sprite_animations(
        &self,
        prefabs: &PrefabLibrary,
        pending: &PendingEntityAssets,
    ) -> Result<()> {
        for (id, prefab) in prefabs {
            for entity in &prefab.entities {
                self.validate_sprite_animation_texture(entity, pending)
                    .with_context(|| format!("prefab {id:?}"))?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_sprite_animation_texture(
        &self,
        entity: &Entity,
        pending: &PendingEntityAssets,
    ) -> Result<()> {
        entity.validate_sprite_animation_texture(
            |id| {
                pending
                    .sprites
                    .get(id)
                    .map(Texture::dimensions)
                    .or_else(|| self.texture_dimensions(id))
            },
            self.cooked_asset_root.is_some(),
        )
    }

    pub(crate) fn read_sprite_textures<'a>(
        &self,
        directory: &CookedAssetDir,
        ids: impl Iterator<Item = &'a AssetId>,
    ) -> Result<BTreeMap<AssetId, Texture>> {
        let mut textures = BTreeMap::new();
        for id in ids.filter(|&id| needs_file(self, id)) {
            if let Entry::Vacant(slot) = textures.entry(id.clone()) {
                let texture = directory
                    .load_texture(id)
                    .with_context(|| format!("sprite texture {id}"))?;
                ensure!(
                    self.textures
                        .get(id)
                        .is_none_or(|loaded| *loaded == texture),
                    "sprite texture {id} differs from its loaded copy"
                );
                slot.insert(texture);
            }
        }
        Ok(textures)
    }
}

fn needs_file(project: &Project, id: &AssetId) -> bool {
    // Embedded glTF textures may already be resident without a file that export can package.
    !project.textures.contains_key(id) || is_shared_gltf_texture_id(id)
}
