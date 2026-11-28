use std::collections::HashSet;

use glam::Mat3;
use zeph_asset::SkinAsset;

use super::{
    CUBE_VERTICES, EntityScene, EntityVisual, MAX_AUTHORED_INDEX_COUNT, MAX_VERTICES,
    PendingEntityAssets, Project, Result, check_entity_vertex_count, ensure, expanded_vertices,
    has_foliage_density, has_foliage_wind,
};

// Every placement contributes raster work even when its mesh indices are shared.
const MAX_INDEXED_DRAW_INDICES: usize = 2 * MAX_AUTHORED_INDEX_COUNT;

impl Project {
    pub(super) fn check_entity_submission(
        &self,
        definition: &crate::Scene,
        scene: &EntityScene,
        hdr: Option<&crate::HdrSettings>,
        vertices: usize,
        pending: &PendingEntityAssets,
        avatar: Option<&SkinAsset>,
    ) -> Result<()> {
        let indexed = self.supports_authored_indexed(scene, hdr, pending, avatar);
        ensure!(
            !definition.source_mesh_coordinates || indexed,
            "source mesh coordinates require an indexed HDR entity scene"
        );
        ensure!(
            indexed || !has_foliage_wind(scene),
            "foliage wind requires an indexed HDR entity scene"
        );
        ensure!(
            indexed || !has_foliage_density(scene),
            "foliage density requires an indexed HDR entity scene"
        );
        if indexed {
            self.check_indexed_budget(scene, pending, vertices)
        } else {
            check_entity_vertex_count(vertices, MAX_VERTICES)
        }
    }

    pub(super) fn check_indexed_budget(
        &self,
        scene: &EntityScene,
        pending: &PendingEntityAssets,
        expanded_indices: usize,
    ) -> Result<()> {
        ensure!(
            expanded_indices <= MAX_INDEXED_DRAW_INDICES,
            "authored indexed scene exceeds the expanded draw limit of {MAX_INDEXED_DRAW_INDICES} indices"
        );
        if expanded_indices <= MAX_AUTHORED_INDEX_COUNT {
            return Ok(());
        }
        let mut packed_indices = 0;
        let mut groups = HashSet::new();
        scene.visit_visual_transforms(|_| true, |visual, world| {
            let asset_material = match visual {
                EntityVisual::Cube => None,
                EntityVisual::Mesh { asset, material } => Some((asset, material.as_deref())),
                EntityVisual::Skinned { .. } => unreachable!("indexed scenes exclude skinning"),
            };
            let basis = crate::presenter::authored_indexed::basis_key(Mat3::from_mat4(world));
            if groups.insert((asset_material, basis)) {
                packed_indices += asset_material.map_or(CUBE_VERTICES, |(asset, _)| {
                    self.mesh_ids.get(asset)
                        .map(|&index| &self.meshes[index as usize])
                        .or_else(|| pending.meshes.get(asset))
                        .map_or(3, expanded_vertices)
                });
                ensure!(
                    packed_indices <= MAX_AUTHORED_INDEX_COUNT,
                    "authored indexed scene exceeds the packed geometry limit of {MAX_AUTHORED_INDEX_COUNT} indices"
                );
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use zeph_asset::{AssetId, Mesh, MeshMaterial, MeshPrimitive, MeshSidedness, MeshVertex};

    use super::*;

    #[test]
    fn indexed_budget_separates_shared_geometry_from_expanded_draws() -> Result<()> {
        let indices = 60_000;
        let mut project = Project::read_manifest(
            br#"{
            "version":1,"title":"Indexed budgets","default_scene":"world","scenes":[
                {"id":"world","title":"World","background":[0,0,0],"hdr":{},
                 "geometry":{"type":"entities","entities":[]}}
            ]
        }"#
            .as_slice(),
        )?;
        let mesh = AssetId::parse("mesh/test")?;
        project.mesh_ids.insert(mesh, 0);
        project.meshes.push(Mesh::new(vec![MeshPrimitive {
            vertices: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
                .map(|position| MeshVertex {
                    position,
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.0; 2],
                    color: [1.0; 4],
                })
                .to_vec(),
            indices: [0, 1, 2].repeat(indices / 3),
            material: MeshMaterial {
                metallic: 0.0,
                roughness: 1.0,
            },
            sidedness: MeshSidedness::Front,
            uv_sets: None,
        }])?);
        let scene = |count, different_bases| -> Result<EntityScene> {
            let entities = (0..count).map(|i| json!({
                "id": format!("plant-{i}"), "name": "Plant",
                "visual": {"type": "mesh", "asset": "mesh/test"},
                "transform": {"translation": [i,0,0], "rotation_degrees": [0,if different_bases {i} else {0},0]}
            })).collect::<Vec<_>>();
            Ok(serde_json::from_value(json!({"entities": entities}))?)
        };
        let shared = MAX_AUTHORED_INDEX_COUNT / indices + 1;
        project.validate_entity_assets(0, &scene(shared, false)?)?;
        let error = project
            .validate_entity_assets(0, &scene(shared, true)?)
            .unwrap_err();
        assert!(error.to_string().contains("packed geometry limit"));
        let overflow = scene(MAX_INDEXED_DRAW_INDICES / indices + 1, false)?;
        let error = project.validate_entity_assets(0, &overflow).unwrap_err();
        assert!(error.to_string().contains("expanded draw limit"));
        Ok(())
    }
}
