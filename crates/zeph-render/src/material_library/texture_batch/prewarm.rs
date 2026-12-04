use std::collections::HashSet;

use zeph_asset::{AssetId, Mesh};

use crate::{Geometry, Project, skinned::skin_materials};

pub(super) fn atlas_only(project: &Project) -> HashSet<&AssetId> {
    let scene_decals = project.scenes.iter().flat_map(|scene| {
        scene
            .entities()
            .into_iter()
            .flat_map(|entities| &entities.entities)
            .filter_map(|entity| entity.components.projected_decal())
            .map(move |decal| (scene.hdr().is_some(), decal))
    });
    let mut candidates: HashSet<_> = scene_decals
        .clone()
        .filter(|(hdr, decal)| *hdr && decal.affect_material)
        .flat_map(|(_, decal)| decal.maps().map(|(id, _)| id))
        .collect();
    if candidates.is_empty() {
        return candidates;
    }

    let color_stamps = scene_decals
        .filter(|(hdr, decal)| !hdr || !decal.affect_material)
        .filter_map(|(_, decal)| decal.texture.as_ref());
    let prefab_maps = project
        .prefabs
        .values()
        .flat_map(|prefab| &prefab.entities)
        .flat_map(|entity| entity.decal_textures())
        .map(|(id, _)| id);
    for id in project
        .non_decal_cooked_asset_ids()
        .chain(imported_texture_ids(project))
        .chain(color_stamps)
        .chain(prefab_maps)
    {
        candidates.remove(id);
    }
    candidates
}

fn imported_texture_ids(project: &Project) -> impl Iterator<Item = &AssetId> {
    let scene_skins = project
        .scenes
        .iter()
        .filter_map(|scene| match &scene.geometry {
            Geometry::Skinned(scene) => scene.loaded.as_deref(),
            _ => None,
        });
    let skins = project
        .entity_skins
        .values()
        .chain(project.root_motion_sources.values())
        .map(|skin| skin.as_ref())
        .chain(scene_skins);
    project
        .meshes
        .iter()
        .filter_map(Mesh::imported_materials)
        .chain(skins.filter_map(skin_materials))
        .flat_map(|data| {
            data.textures
                .keys()
                .chain(data.materials.iter().flat_map(|material| {
                    material
                        .texture_roles()
                        .into_iter()
                        .filter_map(|(_, id, _)| id)
                }))
        })
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, path::Path};

    use anyhow::Result;
    use serde_json::{Value, json};
    use zeph_rhi::TextureSlots;

    use super::*;
    use crate::{SceneTextureCache, TextureSource};

    #[test]
    fn project_prewarm_defers_atlas_only_maps_but_preserves_shared_bindings() -> Result<()> {
        let lit: Value = serde_json::from_str(include_str!(
            "../../../../../projects/showcase/scenes/projected-materials.json"
        ))?;
        let mut standard = lit.clone();
        standard["id"] = json!("standard");
        standard["title"] = json!("Standard");
        standard.as_object_mut().unwrap().remove("hdr");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let cases = [
            (json!([lit.clone()]), json!({}), false, false),
            (
                json!([lit, standard]),
                json!({"shared": {
                    "version": 1,
                    "metallic_roughness_texture": "texture/swatch-metallic-roughness"
                }}),
                true,
                true,
            ),
        ];
        for (scenes, materials, standalone_color, shared_orm) in cases {
            let manifest = serde_json::to_vec(&json!({
                "version": 1, "title": "Residency", "default_scene": "projected-materials",
                "scenes": scenes, "materials": materials,
            }))?;
            let project = Project::read_with_assets(&root, manifest.as_slice())?;
            let mut ids = BTreeSet::new();
            let mut slots = TextureSlots::default();
            SceneTextureCache::default().prepare_project_batched(&project, |sources| {
                for source in sources {
                    if let TextureSource::Cooked(id, _) = source {
                        ids.insert(id.as_str());
                    }
                }
                Ok(sources.iter().map(|_| slots.insert(())).collect())
            })?;
            assert_eq!(ids.contains("texture/landing-stencil"), standalone_color);
            assert_eq!(
                ids.contains("texture/swatch-metallic-roughness"),
                shared_orm
            );
            assert!(!ids.contains("texture/swatch-normal"));
            assert!(!ids.contains("texture/swatch-emissive"));
            assert_eq!(
                ids.iter()
                    .filter(|id| id.starts_with("texture/gltf/"))
                    .count(),
                2
            );
            assert!(
                project
                    .cooked_asset_ids()
                    .any(|id| id.as_str() == "texture/swatch-normal")
            );
        }
        Ok(())
    }
}
