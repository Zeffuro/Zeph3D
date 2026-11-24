use bytemuck::Zeroable;

use crate::LightingUniforms;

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
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms::zeroed(),
    };
    frame.uniforms.light_matrix = translated(0.1);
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
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms::zeroed(),
    };
    frame.uniforms.light_matrix = translated(0.01);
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
