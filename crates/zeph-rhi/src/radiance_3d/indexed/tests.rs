use crate::{VisibilityBasisUpdate, VisibilityLod, radiance_3d::Plan};

use super::*;

fn find(plan: &Plan, center: [f32; 4], vertex: u32) -> Option<[u32; 2]> {
    let words = plan.indexed_lookup_words();
    let data = &words[..words.len() - 4];
    let [offset, mask, limit, _] = words[words.len() - 4..] else {
        unreachable!()
    };
    assert_eq!(offset as usize, plan.receiver_map().len());
    let key = key(center, vertex);
    let slot = hash(key) & mask;
    (0..limit).find_map(|probe| {
        let entry = ((slot + probe) & mask) as usize * ENTRY_WORDS;
        (data[entry..entry + 5] == key).then(|| {
            let pair = data[entry + 5] as usize;
            [plan.receiver_map()[pair], plan.receiver_map()[pair + 1]]
        })
    })
}

#[test]
fn indexed_radiance_maps_cooked_detail_vertices_and_resident_placements() -> Result<()> {
    let vertices = [[0., 0., 0.], [0.5, 0., 0.], [0., 0., 0.5], [0.5, 0., 0.5]].map(|position| {
        VisibilityMaterialVertex {
            position,
            color: [1.0; 4],
            normal_roughness: [0.0, 1.0, 0.0, 1.5],
            emissive_occlusion: [0.5, 0.0, 0.0, 0.0],
            surface: [0.0, 1.0, 0.5, 2.0],
            ..Default::default()
        }
    });
    let mesh = VisibilityMesh::new_textured(vertices.to_vec(), vec![0, 1, 2, 1, 3, 2])?.with_lods(
        vec![6],
        vec![VisibilityLod {
            mesh: VisibilityMesh::new_textured(vertices[..3].to_vec(), vec![0, 1, 2])?,
            error: 0.05,
            draw_counts: vec![3],
        }],
    )?;
    let first = [0.0, 0.0, 0.0, 1.0];
    let other = [2.0, 0.0, 0.0, 0.5];
    let residents = ResidentVisibilityInstances::new_moving(
        [first, other]
            .map(|center_half_size| VisibilityInstance {
                center_half_size,
                color: [1.0; 4],
            })
            .to_vec(),
    )?;
    let surface = IndexedSurface {
        indices: 0..6,
        alpha: AlphaMode::Opaque,
        solid: false,
        mask: None,
        emissive: None,
    };
    let build = |instances| -> Result<Plan> {
        Plan::from_indexed_mesh(
            &[],
            &mesh,
            instances,
            std::slice::from_ref(&surface),
            &[],
            64,
        )?
        .context("expected material-only indexed radiance")
    };
    let plan = build(&residents)?;
    assert_eq!(plan.flat_vertex_count(), 0);
    assert_eq!(plan.material_vertex_count(), 0);
    assert_eq!(
        plan.indexed_lookup_offset(),
        16 * plan.receiver_map().len() as u64
    );
    let near = find(&plan, [-0.0, 0.0, 0.0, 1.0], 0).unwrap();
    assert_ne!(near[0], near[1]);
    assert_eq!(find(&plan, first, 4), Some(near));
    assert_ne!(find(&plan, other, 4).unwrap(), near);
    assert!(find(&plan, first, 7).is_none());
    let words = plan.scene_words();
    assert_eq!(words[words[22] as usize + 1], 4);

    let mut moved = residents.as_slice().to_vec();
    moved[1].center_half_size[0] += 0.25;
    let revised = build(&residents.with_moved_instances(moved.clone())?)?;
    assert!(find(&revised, other, 4).is_none());
    assert!(find(&revised, moved[1].center_half_size, 4).is_some());
    assert_eq!(find(&revised, first, 4), Some(near));
    Ok(())
}

#[test]
fn shared_basis_radiance_keeps_receivers_with_matching_bounds_distinct() -> Result<()> {
    let vertices = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]].map(|position| {
        VisibilityMaterialVertex {
            position,
            color: [1.0; 4],
            normal_roughness: [1.0, 0.0, 0.0, 1.5],
            ..Default::default()
        }
    });
    let mesh = VisibilityMesh::new_authored(vertices.to_vec(), vec![0, 1, 2], vec![vec![3]])?;
    let bounds = [0.0, 0.0, 0.0, 2.0];
    let instance = VisibilityInstance {
        center_half_size: bounds,
        color: [1.0; 4],
    };
    let residents = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![instance; 2]],
        [0, 1],
    )?;
    let basis = |sign: f32| {
        VisibilityBasis::from_columns([[0.0, 2.0 * sign, 0.0], [-sign, 0.0, 0.0], [0.0, 0.0, 0.5]])
    };
    let residents = residents.with_rest_basis_updates(&[
        VisibilityBasisUpdate {
            slot: 0,
            bounds,
            basis: Some(basis(1.0)?),
        },
        VisibilityBasisUpdate {
            slot: 1,
            bounds,
            basis: Some(basis(-1.0)?),
        },
    ])?;
    let surface = IndexedSurface {
        indices: 0..3,
        alpha: AlphaMode::Opaque,
        solid: false,
        mask: None,
        emissive: None,
    };
    let geometry = prepare(&mesh, &residents, &[surface], 0)?;
    assert_eq!(geometry.triangles.len(), 2);
    assert_eq!(geometry.receivers.len(), 6);
    assert_eq!(geometry.receivers[1].key, basis_key(0, 1));
    assert_eq!(geometry.receivers[4].key, basis_key(1, 1));
    assert_eq!(geometry.receivers[1].position, [0.0, 2.0, 0.0]);
    assert_eq!(geometry.receivers[4].position, [0.0, -2.0, 0.0]);
    assert_eq!(geometry.receivers[1].normal, [0.0, 1.0, 0.0]);
    assert_eq!(geometry.receivers[4].normal, [0.0, -1.0, 0.0]);
    assert_eq!(residents.basis_vertex_columns(1)[0][3], 2.0);
    Ok(())
}
