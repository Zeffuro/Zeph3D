use std::{path::Path, time::Duration};

use serde_json::json;
use zeph_rhi::{AlphaMode, Extent, TextureSlots};

use super::*;
use crate::{
    Geometry, SceneRenderer, SceneTextureCache,
    editing::{EditCommand, EditSession},
};

const SCENE: &str = "mixed-indexed-materials";

#[test]
fn mixed_indexed_manifest_requires_distinct_cooked_meshes_and_reserves_all_assets() -> Result<()> {
    let mut manifest = json!({
        "version": 1, "title": "Mixed", "default_scene": "mixed", "scenes": [{
            "id": "mixed", "title": "Mixed", "background": [0.0, 0.0, 0.0],
            "geometry": {
                "type": "mesh_visibility", "mesh": "mesh/one",
                "additional_meshes": ["mesh/two", "mesh/three"],
                "side": 2, "cooked_materials": true
            }
        }]
    });
    let read = |manifest: &serde_json::Value| {
        Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
    };
    let project = read(&manifest)?;
    let ids = project
        .cooked_asset_ids()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    assert_eq!(ids, ["mesh/one", "mesh/two", "mesh/three"]);
    assert_eq!(
        serde_json::to_value(&project)?["scenes"][0]["geometry"],
        manifest["scenes"][0]["geometry"]
    );
    let mut edits = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let error = edits
        .execute(EditCommand::SetVisibilityMaterials {
            scene: "mixed".into(),
            cooked_materials: false,
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("requires cooked materials"));
    assert!(!edits.is_dirty());
    for (field, value, reason) in [
        (
            "cooked_materials",
            json!(false),
            "requires cooked materials",
        ),
        ("side", json!(1), "requires one grid cell per mesh"),
        (
            "additional_meshes",
            json!(["mesh/one"]),
            "requires distinct mesh assets",
        ),
    ] {
        let mut candidate = manifest.clone();
        candidate["scenes"][0]["geometry"][field] = value;
        let error = read(&candidate).unwrap_err();
        assert!(format!("{error:#}").contains(reason));
    }
    manifest["scenes"][0]["geometry"]["additional_meshes"] = json!([]);
    assert!(
        serde_json::to_value(read(&manifest)?)?["scenes"][0]["geometry"]
            .get("additional_meshes")
            .is_none()
    );
    Ok(())
}

#[test]
fn mixed_indexed_lods_require_baked_levels_in_at_least_one_asset() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let manifest = json!({
        "version": 1, "title": "Mixed", "default_scene": "mixed", "scenes": [{
            "id": "mixed", "title": "Mixed", "background": [0.0, 0.0, 0.0],
            "geometry": {
                "type": "mesh_visibility", "mesh": "mesh/coverage-foliage",
                "additional_meshes": ["mesh/crossing-glass"],
                "side": 2, "cooked_materials": true, "lods": true
            }
        }]
    });
    let bytes = serde_json::to_vec(&manifest)?;
    let error = Project::read_with_assets(&path, bytes.as_slice()).unwrap_err();
    assert!(format!("{error:#}").contains("requires at least one mesh cooked with detail levels"));
    Ok(())
}

#[test]
fn mixed_indexed_lods_count_tiers_and_full_detail_draws_by_mesh() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::load(&path)?;
    let index = project.scene_index(Some("mixed-indexed-lods"))?;
    let Geometry::MeshVisibility(grid) = &project.scenes[index].geometry else {
        unreachable!();
    };
    let parts = grid
        .mesh_ids()
        .zip(instance_counts(grid))
        .map(|(asset, count)| {
            let (index, mesh) = mesh_at(&project, asset)?;
            BatchGeometry::new(&project, index, count, true, !mesh.lods().is_empty())
        })
        .collect::<Result<Vec<_>>>()?;
    let mut renderer = SceneRenderer::new(&project, index)?;
    let mut textures = SceneTextureCache::default();
    let mut handles = TextureSlots::default();
    renderer.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
    let extent = Extent {
        width: 960,
        height: 600,
    };
    for (sample, elapsed) in [Duration::ZERO, Duration::from_millis(1200)]
        .into_iter()
        .enumerate()
    {
        if sample != 0 {
            renderer.orbit(0.35, -0.10);
        }
        let expected =
            renderer
                .frame(&project, extent, elapsed)?
                .with_textures(&textures, None, |frame| {
                    frame.validate()?;
                    let batch = frame.visibility.unwrap();
                    let grouped = batch.mesh().unwrap();
                    let lod_view = batch.lod_view().unwrap();
                    let residents = batch.resident_instances().unwrap();
                    assert_eq!(grouped.lod_errors_for_group(0).len(), 0);
                    assert_eq!(grouped.lod_errors_for_group(1).len(), 3);
                    assert_eq!(grouped.lod_errors_for_group(2).len(), 0);
                    let mut visible_by_level = [0; 4];
                    let mut full_detail = 0;
                    let mut selected = 0;
                    let mut start = 0;
                    for (part, &end) in parts.iter().zip(residents.group_ends()) {
                        let classify = lod_view.classifier_for_group(&part.mesh, 0);
                        let mut visible = 0;
                        for instance in &batch.instances()[start..end as usize] {
                            if !batch.view.contains(instance) {
                                continue;
                            }
                            visible += 1;
                            let level = classify(instance);
                            visible_by_level[level] += 1;
                            full_detail += part.mesh.indices().len() / 3;
                            selected += part
                                .ranges
                                .iter()
                                .enumerate()
                                .map(|(draw, range)| {
                                    let alpha =
                                        part.materials[range.kind.material()].definition.alpha_mode;
                                    let indices = range.start..range.end;
                                    if alpha == AlphaMode::Blend {
                                        indices.len() / 3
                                    } else {
                                        part.mesh.lod_index_range(level, draw, indices).len() / 3
                                    }
                                })
                                .sum::<usize>();
                        }
                        assert!(visible > 0);
                        start = end as usize;
                    }
                    assert!(visible_by_level[0] > 0);
                    assert!(visible_by_level[1..].iter().sum::<usize>() > 0);
                    assert!(full_detail > selected);
                    Ok((visible_by_level, full_detail, selected))
                })?;
        let report = renderer.indexed_lod_report().unwrap();
        assert_eq!(
            (
                report.visible_by_level,
                report.full_detail_triangles,
                report.camera_triangles
            ),
            expected
        );
    }
    Ok(())
}

#[test]
fn mixed_indexed_scene_routes_cooked_draws_and_motion_by_mesh() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::load(&path)?;
    let index = project.scene_index(Some(SCENE))?;
    let Geometry::MeshVisibility(grid) = &project.scenes[index].geometry else {
        unreachable!();
    };
    let mut renderer = SceneRenderer::new(&project, index)?;
    let mut textures = SceneTextureCache::default();
    let mut handles = TextureSlots::default();
    renderer.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let sample = |renderer: &mut SceneRenderer, elapsed| {
        renderer
            .frame_at_current_pose(&project, extent, elapsed)?
            .with_textures(&textures, None, |frame| {
                frame.validate()?;
                assert!(frame.lighting.unwrap().uses_cascaded_shadows());
                let batch = frame.visibility.unwrap();
                let mesh = batch.mesh().unwrap();
                let resident = batch.resident_instances().unwrap();
                assert_eq!(resident.group_ends(), &[9, 17, 25]);
                assert!(frame.draws.iter().any(|draw| draw.alpha == AlphaMode::Mask));
                assert!(
                    frame
                        .draws
                        .iter()
                        .any(|draw| draw.alpha == AlphaMode::Blend)
                );

                let (mut draw_start, mut index_start, mut vertex_start) = (0, 0, 0);
                for (group, asset) in grid.mesh_ids().enumerate() {
                    let part = materials::geometry(&project, project.mesh_ids[asset] as usize, 9)?;
                    let draw_end = mesh.draw_group_ends()[group] as usize;
                    let indices = part.mesh.indices();
                    let index_end = index_start + indices.len();
                    assert_eq!(draw_end - draw_start, part.ranges.len());
                    assert!(
                        mesh.indices()[index_start..index_end]
                            .iter()
                            .zip(indices)
                            .all(|(&actual, &local)| usize::from(actual)
                                == vertex_start + usize::from(local))
                    );
                    for (draw, range) in frame.draws[draw_start..draw_end].iter().zip(&part.ranges)
                    {
                        let surface = &part.materials[range.kind.material()];
                        assert_eq!(
                            draw.first_vertex as usize,
                            index_start + range.start as usize
                        );
                        assert_eq!(draw.vertex_count, range.end - range.start);
                        assert_eq!(draw.alpha, surface.definition.alpha_mode);
                        assert_eq!(
                            draw.texture,
                            Some(textures.material(surface, true, true, 1)?)
                        );
                    }
                    draw_start = draw_end;
                    index_start = index_end;
                    vertex_start += part.mesh.material_vertices().unwrap().len();
                }
                assert_eq!(draw_start, frame.draws.len());
                assert_eq!(index_start, mesh.indices().len());
                Ok(resident.clone())
            })
    };
    let base = sample(&mut renderer, Duration::ZERO)?;
    let moved = sample(&mut renderer, Duration::from_millis(1200))?;
    let cycled = sample(&mut renderer, Duration::from_millis(2400))?;
    let (source, origin) = base.translation().unwrap();
    let (moved_source, displacement) = moved.translation().unwrap();
    assert_eq!(origin, [0.0; 3]);
    assert_eq!(displacement, [0.13, 0.19, 0.0]);
    assert!(source.same_allocation(moved_source));
    assert!(base.same_allocation(&cycled));
    assert!(base.same_motion_slots(&moved));
    let mut cells = HashSet::new();
    let mut start = 0;
    for (group, &end) in base.group_ends().iter().enumerate() {
        for index in start..end as usize {
            let [x, y, z, half_size] = base.as_slice()[index].center_half_size;
            let row = (z / 0.90 + 2.0).round() as usize;
            let column = (x / 0.90 + 2.0).round() as usize;
            assert!(cells.insert((row, column)));
            assert_eq!(group, (row * 5 + column) % 3);
            let sign = if (row + column).is_multiple_of(2) {
                1.0
            } else {
                -1.0
            };
            assert_eq!(
                source.negative_words()[index / 32] & (1 << (index % 32)) != 0,
                sign < 0.0
            );
            assert_eq!(
                moved.as_slice()[index].center_half_size,
                [x + 0.13 * sign, y + 0.19 * sign, z, half_size]
            );
        }
        start = end as usize;
    }
    assert_eq!(cells.len(), 25);
    Ok(())
}
