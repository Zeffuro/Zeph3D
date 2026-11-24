use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, ContentHash, CookedAssetDir, Mesh, Texture};

use super::{AuthoredMaterial, Project};

#[derive(Default)]
pub(crate) struct PendingMeshTextures {
    textures: BTreeMap<AssetId, (ContentHash, Texture)>,
}

impl PendingMeshTextures {
    pub(crate) fn prepare(
        &mut self,
        project: &Project,
        directory: &CookedAssetDir,
        asset: &AssetId,
        mesh: &Mesh,
    ) -> Result<()> {
        project.validate_embedded_textures(asset, mesh.imported_materials())?;
        let dependencies = mesh.shared_texture_dependencies();
        if dependencies.is_empty() {
            return Ok(());
        }
        for dependency in dependencies {
            let id = &dependency.id;
            if let Some(hash) = self
                .textures
                .get(id)
                .map(|(hash, _)| hash)
                .or_else(|| project.shared_texture_hashes.get(id))
            {
                ensure!(
                    *hash == dependency.hash,
                    "mesh {asset} shared texture {id} has a stale dependency hash"
                );
                continue;
            }
            let texture = directory
                .load_shared_texture(dependency)
                .with_context(|| format!("mesh {asset} shared texture {id}"))?;
            ensure!(
                project
                    .textures
                    .get(id)
                    .is_none_or(|loaded| *loaded == texture),
                "mesh {asset} shared texture {id} differs from the loaded texture"
            );
            self.textures.insert(id.clone(), (dependency.hash, texture));
        }

        let materials = mesh.imported_materials().expect("shared mesh materials");
        for material in &materials.materials {
            for (role, id, srgb) in AuthoredMaterial::from(material).texture_roles() {
                let Some(id) = id else { continue };
                let texture = materials
                    .textures
                    .get(id)
                    .or_else(|| self.get(id))
                    .or_else(|| project.textures.get(id))
                    .with_context(|| format!("mesh {asset} {role} texture {id} is missing"))?;
                let space = if srgb { "sRGB" } else { "linear" };
                ensure!(
                    texture.srgb() == srgb,
                    "mesh {asset} {role} texture {id} must be {space}"
                );
            }
        }
        Ok(())
    }

    pub(crate) fn get(&self, id: &AssetId) -> Option<&Texture> {
        self.textures.get(id).map(|(_, texture)| texture)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&AssetId, &Texture)> {
        self.textures.iter().map(|(id, (_, texture))| (id, texture))
    }

    pub(crate) fn register(self, project: &mut Project) {
        for (id, (hash, texture)) in self.textures {
            project.textures.entry(id.clone()).or_insert(texture);
            project.shared_texture_hashes.insert(id, hash);
        }
    }
}
