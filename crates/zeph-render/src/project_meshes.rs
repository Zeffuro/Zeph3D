use std::{collections::hash_map::Entry, path::Path};

use anyhow::{Context, Result, ensure};
use zeph_asset::{Mesh, load_mesh};
use zeph_rhi::MAX_VERTICES;

use crate::{
    Geometry, Project,
    entity_scene::{EntityScene, EntityVisual},
    geometry::{CUBE_VERTICES, QUAD_VERTICES},
};

impl Project {
    pub(super) fn load_scene_meshes(&mut self, directory: &Path) -> Result<()> {
        for scene in &self.scenes {
            for asset in scene.mesh_ids() {
                if let Entry::Vacant(slot) = self.mesh_ids.entry(asset.clone()) {
                    let mesh = load_mesh(directory, asset)
                        .with_context(|| format!("scene {}", scene.id))?;
                    ensure!(
                        expanded_vertices(&mesh) <= MAX_VERTICES,
                        "mesh {asset} exceeds the current vertex submission limit of {MAX_VERTICES}"
                    );
                    slot.insert(self.meshes.len() as u32);
                    self.meshes.push(mesh);
                }
            }
            if let Geometry::Hybrid(hybrid) = &scene.geometry {
                let mesh = &self.meshes[self.mesh_ids[&hybrid.mesh] as usize];
                ensure!(
                    expanded_vertices(mesh) + hybrid.sprites.len() * QUAD_VERTICES <= MAX_VERTICES,
                    "hybrid scene {} exceeds the vertex submission limit",
                    scene.id
                );
            }
        }
        self.validate_entity_scene_assets()
    }

    pub(super) fn validate_entity_scene_assets(&self) -> Result<()> {
        for scene in &self.scenes {
            if let Some(entities) = scene.entities() {
                self.validate_entity_assets(entities)
                    .with_context(|| format!("scene {:?}", scene.id))?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_entity_assets(&self, scene: &EntityScene) -> Result<()> {
        let mut vertices = 0;
        for entity in &scene.entities {
            vertices += match &entity.visual {
                Some(EntityVisual::Cube) => CUBE_VERTICES,
                Some(EntityVisual::Mesh { asset }) => {
                    ensure!(
                        self.manifest_mesh_ids.contains(asset),
                        "unknown mesh asset {asset} for entity {:?}",
                        entity.id
                    );
                    // A manifest-only project knows the ID but has no decoded index counts.
                    self.mesh_ids
                        .get(asset)
                        .map_or(3, |index| expanded_vertices(&self.meshes[*index as usize]))
                }
                None => 0,
            };
            ensure!(
                vertices <= MAX_VERTICES,
                "entity scene exceeds the vertex submission limit of {MAX_VERTICES}"
            );
        }
        Ok(())
    }
}

fn expanded_vertices(mesh: &Mesh) -> usize {
    mesh.primitives()
        .iter()
        .map(|primitive| primitive.indices.len())
        .sum()
}
