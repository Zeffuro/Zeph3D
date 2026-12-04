use bytemuck::Zeroable;

use crate::{
    Frame, LightingUniforms, LocalShadowCache, VisibilityFrame, VisibilityMaterialVertex,
    VisibilityMesh,
};

use super::*;

fn translated(x: f32) -> Matrix {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [-x, 0.0, 0.0, 1.0],
    ]
}

fn instance(center: [f32; 3], half_size: f32) -> VisibilityInstance {
    let [x, y, z] = center;
    VisibilityInstance {
        center_half_size: [x, y, z, half_size],
        color: [1.0; 4],
    }
}

fn cascaded_uniforms() -> LightingUniforms {
    let camera_matrix = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, -1.0],
        [0.0, 0.0, 0.1, 0.0],
    ];
    let light_matrix = [
        [0.04, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.02, 0.0],
        [0.0, -0.02, 0.0, 0.0],
        [0.0, 0.0, 0.5, 1.0],
    ];
    let mut uniforms = LightingUniforms {
        camera_matrix,
        light_matrix,
        view_depth: [0.0, 0.0, -1.0, 0.0],
        sun: [0.0, 1.0, 0.0, 1.0],
        ..LightingUniforms::zeroed()
    };
    uniforms.shadow_cascades.depth = [8.0, 10.0, 24.0, 30.0];
    uniforms.shadow_cascades.far_matrix = light_matrix;
    uniforms
}

#[test]
fn receiver_keeps_offscreen_occluders_through_cascade_overlap() -> anyhow::Result<()> {
    let uniforms = cascaded_uniforms();
    let view = VisibilityView::new(uniforms.camera_matrix)?;
    let keep = |receiver: &Receiver, position| {
        let mut light = LightFrustum::new(uniforms.light_matrix).unwrap();
        light.include_receiver(receiver);
        let mut bounds = Bounds::new();
        bounds.include(instance(position, 0.0).center_half_size);
        bounds.clip_planes::<false>(&light, light.mask).is_some()
    };
    for tile in 0..2 {
        let receiver = Receiver::build(&uniforms, view, &uniforms.light_matrix, tile).unwrap();
        assert!(keep(&receiver, [0.0, 20.0, -9.0]));
        assert!(keep(&receiver, [9.05, 5.0, -9.0]));
        assert!(!keep(&receiver, [21.0, 4.0, -8.0]));
    }

    let wide_view = VisibilityView::new(uniforms.camera_matrix.map(|mut column| {
        column[0] *= 0.95;
        column
    }))?;
    let widened = Receiver::build(&uniforms, wide_view, &uniforms.light_matrix, 0).unwrap();
    let normal = Receiver::build(&uniforms, view, &uniforms.light_matrix, 0).unwrap();
    assert!(keep(&widened, [9.45, 5.0, -9.0]));
    assert!(!keep(&normal, [9.45, 5.0, -9.0]));
    assert!(Receiver::build(&uniforms, view, &uniforms.light_matrix, 2).is_none());
    Ok(())
}

#[test]
fn finite_reverse_z_keeps_the_receiver_volume() -> anyhow::Result<()> {
    let mut uniforms = cascaded_uniforms();
    uniforms.camera_matrix[3][3] = 3.25;
    uniforms.view_depth[3] = 3.25;
    let unbounded = uniforms.camera_matrix;
    let infinite = VisibilityView::new(unbounded)?;
    for far in [16.0, 4000.0] {
        let ratio = 0.1 / (far - 0.1);
        uniforms.camera_matrix = unbounded.map(|mut column| {
            column[2] = (1.0 + ratio) * column[2] - ratio * column[3];
            column
        });
        let finite = VisibilityView::new(uniforms.camera_matrix)?;
        let mut infinite_uniforms = uniforms;
        infinite_uniforms.camera_matrix = unbounded;
        for tile in 0..2 {
            let a = Receiver::build(&infinite_uniforms, infinite, &uniforms.light_matrix, tile)
                .expect("infinite reverse Z");
            let b = Receiver::build(&uniforms, finite, &uniforms.light_matrix, tile)
                .expect("finite reverse Z");
            assert_eq!(a.planes().len(), b.planes().len());
            assert!(
                a.planes()
                    .iter()
                    .flatten()
                    .zip(b.planes().iter().flatten())
                    .all(|(a, b)| (a - b).abs() <= 1.0e-5)
            );
        }
    }
    Ok(())
}

#[test]
fn receiver_rejects_an_oblique_near_plane_that_reverses_the_slice() -> anyhow::Result<()> {
    let mut uniforms = cascaded_uniforms();
    uniforms.camera_matrix = [
        [1.0e-6, 0.0, 5.0e-7, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [6.0, 0.0, 1.0, -1.0],
        [20.0, 0.0, 0.2, 0.0],
    ];
    uniforms.shadow_cascades.depth = [21.0, 24.0, 27.0, 30.0];
    let view = VisibilityView::new(uniforms.camera_matrix)?;
    assert!(Receiver::build(&uniforms, view, &uniforms.light_matrix, 0).is_none());
    Ok(())
}

#[test]
fn slope_corrected_taps_keep_casters_past_the_slice_end() -> anyhow::Result<()> {
    let mut uniforms = cascaded_uniforms();
    uniforms.sun = [0.0, 0.0, 1.0, 1.0];
    uniforms.light_matrix[1] = [0.0, 0.02, 0.0, 0.0];
    uniforms.light_matrix[2] = [0.0, 0.0, 0.02, 0.0];
    let view = VisibilityView::new(uniforms.camera_matrix)?;
    let receiver = Receiver::build(&uniforms, view, &uniforms.light_matrix, 0).unwrap();
    let mut light = LightFrustum::new(uniforms.light_matrix).unwrap();
    light.include_receiver(&receiver);
    for (depth, expected) in [(10.75, true), (12.0, false)] {
        let mut bounds = Bounds::new();
        bounds.include(instance([0.0, 0.0, -depth], 0.05).center_half_size);
        assert_eq!(
            bounds.clip_planes::<false>(&light, light.mask).is_some(),
            expected
        );
    }
    Ok(())
}

#[test]
fn receiver_rejects_mismatched_cameras_and_debug_views() -> anyhow::Result<()> {
    let mut uniforms = cascaded_uniforms();
    let mut other = uniforms.camera_matrix;
    other[3][0] = 0.1;
    let view = VisibilityView::new(other)?;
    assert!(Receiver::build(&uniforms, view, &uniforms.light_matrix, 0).is_none());
    let view = VisibilityView::new(uniforms.camera_matrix)?;
    uniforms.settings[2] = 9.0;
    assert!(Receiver::build(&uniforms, view, &uniforms.light_matrix, 0).is_none());
    uniforms.settings[2] = 0.0;
    uniforms.eye[3] = 1.0;
    assert!(Receiver::build(&uniforms, view, &uniforms.light_matrix, 0).is_none());
    Ok(())
}

#[test]
fn fixed_light_updates_tiles_when_the_receiver_moves() -> anyhow::Result<()> {
    let resident = ResidentVisibilityInstances::new(vec![
        instance([0.0, 15.0, -6.0], 0.1),
        instance([18.0, 15.0, -6.0], 0.1),
    ])?;
    let mut lighting = LightingFrame {
        radiance_3d: None,
        material_decals: None,
        environment: None,
        vertices: &[],
        uniforms: cascaded_uniforms(),
    };
    let mut casters = IndexedShadowCasters::default();
    let mut prepare = |lighting: &LightingFrame<'_>, camera| {
        casters.prepare_with_receiver(&resident, lighting, camera);
        let tile = casters.tile(0).unwrap();
        (
            tile.revision,
            tile.instances
                .iter()
                .map(|instance| instance.center_half_size[0])
                .collect::<Vec<_>>(),
        )
    };
    let first = Some(VisibilityView::new(lighting.uniforms.camera_matrix)?);
    let (revision, positions) = prepare(&lighting, first);
    assert_eq!(positions, [0.0]);
    assert_eq!(prepare(&lighting, first).0, revision);
    lighting.uniforms.camera_matrix[3][0] = -18.0;
    let second = Some(VisibilityView::new(lighting.uniforms.camera_matrix)?);
    let (moved, positions) = prepare(&lighting, second);
    assert_ne!(moved, revision);
    assert_eq!(positions, [18.0]);
    assert_eq!(prepare(&lighting, None).1, [0.0, 18.0]);
    Ok(())
}

#[test]
fn hierarchy_keeps_every_candidate_in_the_light_frustum() -> anyhow::Result<()> {
    let instances: Vec<_> = (0..4096)
        .map(|index| {
            let px = (index % 16) as f32 * 0.47 - 3.9;
            let py = (index / 16 % 16) as f32 * 0.51 - 3.5;
            let pz = (index / 256) as f32 * 0.47 - 2.75;
            instance([px, py, pz], 0.04 + (index % 5) as f32 * 0.12)
        })
        .collect();
    let mut tree = CasterTree::default();
    tree.rebuild(&instances);
    for mut matrix in [translated(-2.0), translated(0.0), translated(3.0)] {
        for perspective in [false, true] {
            if perspective {
                matrix[2][3] = 0.75;
                matrix[1][0] = 0.3;
                matrix[0][2] = -0.5;
            }
            let mut reference = Vec::new();
            let reference_view = VisibilityView::new(matrix)?;
            reference_view.select(&instances, &mut reference);
            let mut selected = Vec::new();
            let view = LightFrustum::new(matrix).unwrap();
            assert!(!tree.select(&view, &instances, &mut selected));
            assert!(selected.len() < instances.len() / 2);
            selected.sort_unstable();
            assert!(selected.windows(2).all(|pair| pair[0] != pair[1]));
            assert!(
                reference
                    .iter()
                    .all(|id| selected.binary_search(id).is_ok())
            );
            assert!(selected.iter().all(|&id| {
                let [x, y, z, half] = instances[id as usize].center_half_size;
                reference_view.planes.iter().all(|&[a, b, c, d]| {
                    a * x + b * y + c * z + d + half * (a.abs() + b.abs() + c.abs()) >= -1.0e-4
                })
            }));
        }
    }
    Ok(())
}

#[test]
fn moving_slots_refit_the_tree_and_upload_current_casters() -> anyhow::Result<()> {
    let instances: Vec<_> = (0..1024)
        .map(|index| {
            let x = (index % 32) as f32 * 0.3 - 4.8;
            let y = (index / 32) as f32 * 0.2 - 3.2;
            instance([x, y, 0.5], 0.09)
        })
        .collect();
    let base = ResidentVisibilityInstances::new_moving(instances.clone())?;
    let mut casters = IndexedShadowCasters::default();
    let mut frame = LightingFrame {
        radiance_3d: None,
        material_decals: None,
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms::zeroed(),
    };
    frame.uniforms.light_matrix = translated(0.1);
    frame.uniforms.sun[3] = 1.0;
    casters.prepare(&base, &frame);
    let partition = casters.tree.ids.clone();
    let mut revision = casters.tile(0).unwrap().revision;
    for (x_scale, shift) in [(-1.0, 0.25), (1.0, -0.75), (-1.0, -0.4)] {
        let moving = base.with_moved_instances(
            instances
                .iter()
                .map(|instance| {
                    let [x, y, z, half] = instance.center_half_size;
                    VisibilityInstance {
                        center_half_size: [x * x_scale + shift, y - shift, z, half * 1.4],
                        ..*instance
                    }
                })
                .collect(),
        )?;
        casters.prepare(&moving, &frame);
        assert_eq!(casters.tree.ids, partition);
        let tile = casters.tile(0).unwrap();
        assert!(!tile.all_resident && tile.revision != revision);
        revision = tile.revision;

        let mut reference = Vec::new();
        VisibilityView::new(frame.uniforms.light_matrix)?.select(moving.as_slice(), &mut reference);
        let tile_ids = &casters.tiles[0].ids;
        assert!(!reference.is_empty());
        assert!(reference.iter().all(|id| tile_ids.contains(id)));
        let view = LightFrustum::new(frame.uniforms.light_matrix).unwrap();
        for (&id, actual) in tile_ids.iter().zip(tile.instances) {
            let mut bounds = Bounds::new();
            bounds.include(actual.center_half_size);
            assert!(bounds.clip_planes::<false>(&view, ALL_PLANES).is_some());
            assert_eq!(
                actual.center_half_size,
                moving.as_slice()[id as usize].center_half_size
            );
        }
    }
    Ok(())
}

#[test]
fn fresh_grouped_casters_refit_one_bound_and_rebuild_after_regrouping() -> anyhow::Result<()> {
    let mut instances: Vec<_> = (0..32)
        .map(|index| instance([index as f32 * 0.25 - 3.9, 0.0, 0.5], 0.06))
        .collect();
    let batch = |instances: &[VisibilityInstance], split| {
        let (first, second) = instances.split_at(split);
        ResidentVisibilityInstances::new_authored_groups(vec![first.to_vec(), second.to_vec()])
    };
    let mut lighting = LightingFrame {
        radiance_3d: None,
        material_decals: None,
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms::zeroed(),
    };
    lighting.uniforms.light_matrix = translated(0.0);
    lighting.uniforms.sun[3] = 1.0;
    let mut casters = IndexedShadowCasters::default();
    let mut fresh = IndexedShadowCasters::default();
    casters.prepare(&batch(&instances, 16)?, &lighting);
    let starting_ids = casters.tree.ids.clone();
    let starting_revision = casters.tile(0).unwrap().revision;

    instances[31] = instance([-0.4, 0.0, 0.5], 0.25);
    let moved = batch(&instances, 16)?;
    casters.prepare(&moved, &lighting);
    fresh.prepare(&moved, &lighting);
    assert_eq!(casters.tree.ids, starting_ids);
    assert_ne!(fresh.tree.ids, starting_ids);
    let tile = casters.tile(0).unwrap();
    assert_ne!(tile.revision, starting_revision);
    assert!(casters.tiles[0].ids.contains(&31));
    assert_eq!(casters.tiles[0].ids, fresh.tiles[0].ids);
    assert_eq!(tile.group_ranges, fresh.tile(0).unwrap().group_ranges);
    assert_eq!(
        bytemuck::cast_slice::<_, u8>(tile.instances),
        bytemuck::cast_slice::<_, u8>(fresh.tile(0).unwrap().instances)
    );

    let regrouped = batch(&instances, 17)?;
    casters.prepare(&regrouped, &lighting);
    assert_eq!(casters.tree.ids, fresh.tree.ids);
    assert!(!can_refit_grouped_bounds(&moved, &regrouped));
    instances[0] = instance([0.55, 0.0, 0.5], 0.06);
    instances[1] = instance([0.45, 0.0, 0.5], 0.06);
    let moved_twice = batch(&instances, 17)?;
    assert!(!can_refit_grouped_bounds(&regrouped, &moved_twice));
    casters.prepare(&moved_twice, &lighting);
    fresh = IndexedShadowCasters::default();
    fresh.prepare(&moved_twice, &lighting);
    assert_eq!(casters.tree.ids, fresh.tree.ids);
    assert_eq!(casters.tiles[0].ids, fresh.tiles[0].ids);
    Ok(())
}

#[test]
fn pruned_tree_matches_full_plane_selection_after_redistribution() {
    let mut instances: Vec<_> = (0..4096)
        .map(|index| {
            let x = (index % 64) as f32 * 0.125 - 4.0;
            let z = (index / 64) as f32 * 0.125 - 4.0;
            instance([x, (index % 5) as f32 * 0.25 - 0.5, z], 0.125)
        })
        .collect();
    let mut tree = CasterTree::default();
    tree.rebuild(&instances);
    let mut tilted = translated(-0.75);
    tilted[1][0] = 0.3;
    tilted[2][3] = 0.25;
    tilted[0][2] = -0.5;
    let planes =
        [translated(0.0), translated(0.5), tilted].map(|matrix| LightFrustum::new(matrix).unwrap());
    let mut selected = Vec::new();
    for angle in [0.0_f32, 0.7, -1.2] {
        let (sin, cos) = angle.sin_cos();
        for (index, instance) in instances.iter_mut().enumerate() {
            let [x, y, z, half] = instance.center_half_size;
            let sin = if index % 2 == 0 { sin } else { -sin };
            instance.center_half_size = [cos * x - sin * z, y, sin * x + cos * z, half];
        }
        tree.refit(&instances);
        for view in &planes {
            let reference: Vec<_> = tree
                .ids
                .iter()
                .copied()
                .filter(|&id| {
                    let mut bounds = Bounds::new();
                    bounds.include(instances[id as usize].center_half_size);
                    bounds.clip_planes::<false>(view, ALL_PLANES).is_some()
                })
                .collect();
            assert!(!reference.is_empty() && reference.len() < instances.len());
            selected.clear();
            assert!(!tree.select(view, &instances, &mut selected));
            assert_eq!(selected, reference);
        }
    }
}

#[test]
fn local_shadow_groups_follow_membership_and_layout_during_motion() -> anyhow::Result<()> {
    let base = ResidentVisibilityInstances::new_moving_authored_groups(vec![
        vec![instance([0.0, 0.0, 0.5], 0.1)],
        vec![instance([3.0, 0.0, 0.5], 0.1)],
        vec![instance([0.5, 0.0, 0.5], 0.1)],
    ])?;
    let mut lighting = LightingFrame {
        radiance_3d: None,
        material_decals: None,
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms::zeroed(),
    };
    lighting.uniforms.light_matrix = translated(0.0);
    lighting.uniforms.local_shadows.counts[0] = 1;
    lighting.uniforms.local_shadows.matrices[0] = translated(0.0);
    let mut casters = IndexedShadowCasters::default();
    casters.prepare(&base, &lighting);
    let tile = casters.tile(2).unwrap();
    let revision = tile.revision;
    let ranges = tile.group_ranges.unwrap().clone();
    assert_eq!(ranges.range(0), 0..1);
    assert_eq!(ranges.range(1), 1..1);
    assert_eq!(ranges.range(2), 1..2);

    let mut positions = base.as_slice().to_vec();
    positions[0].center_half_size[0] = 0.25;
    let moved = base.with_moved_instances(positions.clone())?;
    casters.prepare(&moved, &lighting);
    let tile = casters.tile(2).unwrap();
    assert_ne!(tile.revision, revision);
    assert_eq!(tile.group_ranges, Some(&ranges));
    assert_eq!(tile.instances[0].center_half_size[0], 0.25);

    positions[0].center_half_size[0] = 3.0;
    positions[1].center_half_size[0] = 0.25;
    let switched = moved.with_moved_instances(positions.clone())?;
    casters.prepare(&switched, &lighting);
    let ranges = casters.tile(2).unwrap().group_ranges.unwrap();
    assert_eq!(ranges.range(0), 0..0);
    assert_eq!(ranges.range(1), 0..1);
    assert_eq!(ranges.range(2), 1..2);

    let regrouped = ResidentVisibilityInstances::new_moving_authored_groups(vec![
        positions[..2].to_vec(),
        Vec::new(),
        positions[2..].to_vec(),
    ])?;
    casters.prepare(&regrouped, &lighting);
    let ranges = casters.tile(2).unwrap().group_ranges.unwrap();
    assert_eq!(ranges.range(0), 0..1);
    assert_eq!(ranges.range(1), 1..1);
    assert_eq!(ranges.range(2), 1..2);
    Ok(())
}

#[test]
fn local_seed_partitions_all_resident_and_restores_empty_moving_faces() -> anyhow::Result<()> {
    let static_pose = instance([0.0, 0.0, 0.5], 0.1);
    let moving_pose = instance([0.5, 0.0, 0.5], 0.1);
    let base = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![static_pose], vec![moving_pose]],
        [1],
    )?;
    let mut lighting = LightingFrame {
        radiance_3d: None,
        material_decals: None,
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms::zeroed(),
    };
    lighting.uniforms.light_matrix = translated(0.0);
    lighting.uniforms.sun[3] = 1.0;
    lighting.uniforms.local_shadows.counts[0] = 1;
    lighting.uniforms.local_shadows.matrices[0] = translated(0.0);
    let mut casters = IndexedShadowCasters::default();
    casters.prepare(&base, &lighting);
    assert!(casters.tile(2).unwrap().all_resident);
    casters.prepare_with_local_update(&base, &lighting, None, LocalShadowUpdate::Seed);
    assert!(casters.tile(0).unwrap().all_resident);
    let static_tile = casters.static_local_tile(0).unwrap();
    assert_eq!(
        bytemuck::cast_slice::<_, f32>(static_tile.instances),
        bytemuck::cast_slice::<_, f32>(&[static_pose])
    );
    assert_eq!(static_tile.group_ranges.unwrap().range(1), 1..1);
    let moving_tile = casters.tile(2).unwrap();
    assert_eq!(moving_tile.group_ranges.unwrap().range(0), 0..0);
    assert_eq!(moving_tile.group_ranges.unwrap().range(1), 0..1);
    let mut departed = moving_pose;
    departed.center_half_size[0] = 3.0;
    let moved = base.with_moved_instances(vec![static_pose, departed])?;
    casters.prepare_with_local_update(&moved, &lighting, None, LocalShadowUpdate::Restore);
    assert!(casters.tile(2).unwrap().instances.is_empty());
    assert!(casters.static_local_tile(0).is_none());
    casters.prepare_with_local_update(&base, &lighting, None, LocalShadowUpdate::Reuse);
    casters.prepare_with_local_update(&base, &lighting, None, LocalShadowUpdate::Restore);
    assert_eq!(casters.tile(2).unwrap().instances.len(), 1);
    casters.prepare(&base, &lighting);
    assert!(casters.tile(2).unwrap().all_resident);
    Ok(())
}

#[test]
fn inactive_slots_invalidate_live_depth_and_preserve_static_local_depth() -> anyhow::Result<()> {
    let vertex = VisibilityMaterialVertex {
        color: [1.0; 4],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    };
    let mesh =
        VisibilityMesh::new_authored(vec![vertex; 3], vec![0, 1, 2, 0, 1, 2], vec![vec![3]; 2])?;
    let groups = vec![
        vec![instance([0.0, 0.0, 0.5], 0.1)],
        vec![instance([0.5, 0.0, 0.5], 0.1)],
    ];
    let base = ResidentVisibilityInstances::new_partitioned_authored_groups(groups.clone(), [1])?;
    let hidden = base.with_inactive_slots(&[1])?;
    let all_moving = ResidentVisibilityInstances::new_partitioned_authored_groups(groups, [0, 1])?;
    let all_hidden = all_moving.with_inactive_slots(&[0, 1])?;
    let clip = translated(0.0);
    let view = VisibilityView::new(clip)?;
    let mut lighting = LightingFrame {
        radiance_3d: None,
        material_decals: None,
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms::zeroed(),
    };
    lighting.uniforms.light_matrix = clip;
    lighting.uniforms.sun[3] = 1.0;
    lighting.uniforms.local_shadows.counts[0] = 1;
    lighting.uniforms.local_shadows.matrices[0] = clip;
    let frame = |resident| Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(lighting),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(VisibilityFrame::with_mesh(view, &mesh, resident)),
    };
    let mut cache = LocalShadowCache::default();
    let mut casters = IndexedShadowCasters::default();
    let update = cache.begin_frame_with_static_depth(frame(&base));
    assert_eq!(update, LocalShadowUpdate::Seed);
    casters.prepare_with_local_update(&base, &lighting, None, update);
    assert!(casters.tile(0).unwrap().all_resident);
    assert_eq!(casters.static_local_tile(0).unwrap().instances.len(), 1);
    assert_eq!(casters.tile(2).unwrap().instances.len(), 1);
    cache.commit();

    let update = cache.begin_frame_with_static_depth(frame(&hidden));
    assert_eq!(update, LocalShadowUpdate::Restore);
    casters.prepare_with_local_update(&hidden, &lighting, None, update);
    let directional = casters.tile(0).unwrap();
    assert!(!directional.all_resident);
    assert_eq!(directional.instances.len(), 1);
    assert_eq!(directional.group_ranges.unwrap().range(1), 1..1);
    assert!(casters.tile(2).unwrap().instances.is_empty());
    cache.commit();
    assert_eq!(
        cache.begin_frame_with_static_depth(frame(&hidden)),
        LocalShadowUpdate::Reuse
    );
    let update = cache.begin_frame_with_static_depth(frame(&base));
    assert_eq!(update, LocalShadowUpdate::Restore);
    casters.prepare_with_local_update(&base, &lighting, None, update);
    assert_eq!(casters.tile(2).unwrap().instances.len(), 1);

    let mut invalid_frustum = lighting;
    invalid_frustum.uniforms.local_shadows.matrices[0][0][0] = f32::NAN;
    casters.prepare(&all_hidden, &invalid_frustum);
    for tile in [0, 2] {
        let tile = casters.tile(tile).unwrap();
        assert!(!tile.all_resident);
        assert!(tile.instances.is_empty());
        assert_eq!(tile.group_ranges.unwrap().range(1), 0..0);
    }
    Ok(())
}

#[test]
fn pruned_tree_keeps_inside_planes_when_child_support_overflows() {
    let view = LightFrustum::new([
        [0.0, 0.0, 0.0, 2.0],
        [0.0; 4],
        [0.0, 0.0, 1.0, 0.0],
        [0.0; 4],
    ])
    .unwrap();
    let mut instances = vec![instance([1.0e34, 0.0, -1.0e34], 1.0); LEAF_SIZE];
    instances.extend([instance([2.0e38, 0.0, 1.0e34], 1.0); LEAF_SIZE]);
    let mut tree = CasterTree::default();
    tree.rebuild(&instances);
    let remaining = tree.nodes[0].bounds.clip_planes::<true>(&view, ALL_PLANES);
    assert_eq!(remaining, Some(1 << 4));
    let right = &tree.nodes[tree.nodes[0].right];
    assert_eq!(
        right.bounds.clip_planes::<true>(&view, ALL_PLANES),
        Some(0b10_1111)
    );
    let mut selected = Vec::new();
    assert!(!tree.select(&view, &instances, &mut selected));
    assert_eq!(selected, tree.ids[right.ids.clone()]);
}

#[test]
fn tile_revisions_follow_selection_resident_and_effect_changes() -> anyhow::Result<()> {
    let mut casters = IndexedShadowCasters::default();
    let instances = vec![
        instance([0.0, 0.0, 0.5], 0.1),
        instance([1.2, 0.0, 0.5], 0.2),
        instance([5.0, 0.0, 0.5], 0.1),
    ];
    let resident = ResidentVisibilityInstances::new(instances.clone())?;
    let mut frame = LightingFrame {
        radiance_3d: None,
        material_decals: None,
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms::zeroed(),
    };
    frame.uniforms.light_matrix = translated(0.01);
    frame.uniforms.sun[3] = 1.0;
    frame.uniforms.shadow_cascades.depth[3] = 20.0;
    frame.uniforms.shadow_cascades.far_matrix = translated(5.0);
    frame.uniforms.local_shadows.counts[0] = 1;
    frame.uniforms.local_shadows.matrices[0] = translated(-12.0);
    casters.prepare(&resident, &frame);
    let near = casters.tile(0).unwrap();
    assert_eq!(near.instances.len(), 2);
    assert!(!near.all_resident);
    let (near_revision, far_revision, local_revision) = (
        near.revision,
        casters.tile(1).unwrap().revision,
        casters.tile(2).unwrap().revision,
    );
    assert_eq!(
        casters.tile(1).unwrap().instances[0].center_half_size[0],
        5.0
    );
    assert!(casters.tile(2).unwrap().instances.is_empty());
    assert!(casters.tile(3).is_none());
    frame.uniforms.light_matrix = translated(0.05);
    frame.uniforms.local_shadows.matrices[0] = translated(5.0);
    casters.prepare(&resident, &frame);
    assert_eq!(casters.tile(0).unwrap().revision, near_revision);
    assert_eq!(casters.tile(1).unwrap().revision, far_revision);
    assert_ne!(casters.tile(2).unwrap().revision, local_revision);
    assert_eq!(casters.tile(2).unwrap().instances.len(), 1);
    let local_revision = casters.tile(2).unwrap().revision;
    frame.uniforms.settings[2] = 11.0;
    casters.prepare(&resident, &frame);
    assert!(casters.tile(2).is_none());
    frame.uniforms.settings[2] = 0.0;
    casters.prepare(&resident, &frame);
    assert_eq!(casters.tile(2).unwrap().revision, local_revision);

    let replacement = ResidentVisibilityInstances::new(vec![instance([0.0, 0.0, 0.5], 0.1)])?;
    casters.prepare(&replacement, &frame);
    assert!(casters.tile(0).unwrap().all_resident);
    assert_ne!(casters.tile(0).unwrap().revision, near_revision);
    assert!(casters.tile(1).unwrap().instances.is_empty());
    let empty = ResidentVisibilityInstances::new(vec![])?;
    casters.prepare(&empty, &frame);
    assert!(casters.tile(0).unwrap().instances.is_empty());
    assert!(!casters.tile(0).unwrap().all_resident);
    Ok(())
}

#[test]
fn zero_sun_suspends_directional_tiles_until_lighting_or_debug_needs_them() -> anyhow::Result<()> {
    let mut casters = IndexedShadowCasters::default();
    let in_light = instance([0.0, 0.0, 0.5], 0.1);
    let outside = instance([3.0, 0.0, 0.5], 0.1);
    let resident =
        ResidentVisibilityInstances::new_moving_authored_groups(vec![vec![in_light, outside]])?;
    let mut frame = LightingFrame {
        radiance_3d: None,
        material_decals: None,
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms::zeroed(),
    };
    frame.uniforms.sun[3] = 1.0;
    frame.uniforms.light_matrix = translated(0.0);
    frame.uniforms.shadow_cascades.depth[3] = 20.0;
    frame.uniforms.shadow_cascades.far_matrix = frame.uniforms.light_matrix;
    frame.uniforms.local_shadows.counts[0] = 1;
    frame.uniforms.local_shadows.matrices[0] = frame.uniforms.light_matrix;
    casters.prepare(&resident, &frame);
    let revision = casters.tile(0).unwrap().revision;
    let local_revision = casters.tile(2).unwrap().revision;

    frame.uniforms.sun[3] = 0.0;
    casters.prepare(&resident, &frame);
    assert!(casters.tile(0).is_none());
    assert!(casters.tile(1).is_none());
    assert_eq!(casters.tile(2).unwrap().revision, local_revision);

    let shifted = instance([0.5, 0.0, 0.5], 0.1);
    let moved = resident.with_moved_instances(vec![shifted, outside])?;
    casters.prepare(&moved, &frame);
    assert!(casters.tile(0).is_none());
    assert_eq!(
        casters.tile(2).unwrap().instances[0].center_half_size[0],
        0.5
    );

    for view in [1.0, 11.0] {
        frame.uniforms.settings[2] = view;
        casters.prepare(&moved, &frame);
        for index in 0..2 {
            let tile = casters.tile(index).unwrap();
            assert_ne!(tile.revision, revision);
            assert_eq!(tile.instances[0].center_half_size[0], 0.5);
            assert_eq!(tile.group_ranges.unwrap().range(0), 0..1);
        }
    }

    frame.uniforms.settings[2] = 0.0;
    frame.uniforms.sun[3] = 1.0;
    casters.prepare(&moved, &frame);
    assert_eq!(
        casters.tile(0).unwrap().instances[0].center_half_size[0],
        0.5
    );
    assert_eq!(
        casters.tile(2).unwrap().instances[0].center_half_size[0],
        0.5
    );
    Ok(())
}
