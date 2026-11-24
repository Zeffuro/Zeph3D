use crate::{
    DrawTexture, TextureSampler, TextureSlots, VisibilityFrame, VisibilityMaterialVertex,
    VisibilityView,
};

use super::*;

fn plane(z: f32) -> [VisibilityMaterialVertex; 3] {
    [[-0.8, -0.8, z], [0.8, -0.8, z], [0.0, 0.8, z]].map(|position| VisibilityMaterialVertex {
        position,
        color: [1.0, 1.0, 1.0, 0.5],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    })
}

fn instance(x: f32, z: f32, half_size: f32) -> VisibilityInstance {
    VisibilityInstance {
        center_half_size: [x, 0.0, z, half_size],
        color: [1.0; 4],
    }
}

#[test]
fn blend_orders_ranges_across_instances_and_reuses_the_static_camera() -> Result<()> {
    let mesh = VisibilityMesh::new_textured([plane(-0.6), plane(0.6)].concat(), (0..6).collect())?;
    let resident = ResidentVisibilityInstances::new(vec![
        instance(0.0, 0.35, 0.35),
        instance(0.0, 0.65, 0.35),
        instance(3.0, 0.5, 0.1),
    ])?;
    let texture = TextureSlots::default().insert(());
    let draws = [0, 3].map(|first_vertex| Draw {
        first_vertex,
        vertex_count: 3,
        texture: Some(DrawTexture::DetailedMaterial {
            base_color: texture,
            metallic_roughness: texture,
            normal: texture,
            occlusion: texture,
            emissive: texture,
            samplers: [TextureSampler::default(); 5],
            separate_uvs: true,
        }),
        alpha: AlphaMode::Blend,
    });
    let clip = |reverse: bool| {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, if reverse { -1.0 } else { 1.0 }, 0.0],
            [0.0, 0.0, if reverse { 1.0 } else { 0.0 }, 1.0],
        ]
    };
    let frame = |reverse| -> Result<_> {
        Ok(Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &draws,
            lighting: None,
            visibility: Some(VisibilityFrame::with_mesh(
                VisibilityView::new(clip(reverse))?,
                &mesh,
                &resident,
            )),
        })
    };
    let mut blend = IndexedBlend::default();
    let order = |state: &IndexedBlend| {
        let ids = state
            .instances()
            .iter()
            .map(|instance| instance.center_half_size[2]);
        let ranges = state
            .runs()
            .iter()
            .flat_map(|run| (0..run.instance_count).map(move |_| run.draw_index));
        ranges.zip(ids).collect::<Vec<_>>()
    };
    let forward = frame(false)?;
    forward.validate()?;
    blend.prepare(forward)?;
    assert_eq!(order(&blend), [(0, 0.35), (0, 0.65), (1, 0.35), (1, 0.65)]);
    assert_eq!(
        blend
            .runs()
            .iter()
            .map(|run| run.first_instance)
            .collect::<Vec<_>>(),
        [0, 2]
    );
    let revision = blend.revision();
    blend.prepare(forward)?;
    assert_eq!(blend.revision(), revision);
    blend.prepare(frame(true)?)?;
    assert_ne!(blend.revision(), revision);
    assert_eq!(order(&blend), [(1, 0.65), (1, 0.35), (0, 0.65), (0, 0.35)]);

    let weighted = Frame {
        visibility: forward
            .visibility
            .map(|frame| frame.with_transparency(IndexedTransparency::Weighted)),
        ..forward
    };
    weighted.validate()?;
    blend.prepare(weighted)?;
    assert_eq!(blend.visible_ids(), Some(&[0, 1][..]));
    assert_eq!(blend.instances().len(), 2);
    assert_eq!(
        blend.runs(),
        [0, 1].map(|draw_index| IndexedBlendRun {
            draw_index,
            first_instance: 0,
            instance_count: 2,
        })
    );
    let revision = blend.revision();
    blend.prepare(weighted)?;
    assert_eq!(blend.revision(), revision);
    blend.prepare_for(weighted, IndexedTransparency::Sorted)?;
    assert_ne!(blend.revision(), revision);
    assert_eq!(order(&blend), [(0, 0.35), (0, 0.65), (1, 0.35), (1, 0.65)]);

    let mut invalid = forward;
    invalid.clear[3] = 0.5;
    assert!(invalid.validate().is_err());
    let mut invalid_ranges = draws;
    invalid_ranges[0].first_vertex = u32::MAX;
    assert!(
        blend
            .prepare(Frame {
                draws: &invalid_ranges,
                ..forward
            })
            .is_err()
    );
    let mut solid = draws;
    solid
        .iter_mut()
        .for_each(|draw| draw.alpha = AlphaMode::Opaque);
    blend.prepare(Frame {
        draws: &solid,
        ..forward
    })?;
    assert!(blend.runs().is_empty() && blend.instances().is_empty());
    blend.prepare(forward)?;
    assert_eq!(order(&blend), [(0, 0.35), (0, 0.65), (1, 0.35), (1, 0.65)]);
    Ok(())
}

#[test]
fn perspective_depth_comes_from_clip_w() {
    let matrix = [
        [0.0, 0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.1, 0.0],
    ];
    assert_eq!(depth_direction(&matrix), [1.0, 0.0, 0.0]);
}

#[test]
fn grouped_blend_routes_only_its_instances_and_sorts_across_meshes() -> Result<()> {
    let mesh = VisibilityMesh::new_grouped(vec![
        (
            VisibilityMesh::new_textured(plane(-0.2).to_vec(), vec![0, 1, 2])?,
            vec![3],
        ),
        (
            VisibilityMesh::new_textured(plane(0.2).to_vec(), vec![0, 1, 2])?,
            vec![3],
        ),
    ])?;
    assert_eq!(mesh.indices(), [0, 1, 2, 3, 4, 5]);
    let groups = ResidentVisibilityInstances::new_grouped(
        vec![
            vec![instance(0.0, 0.6, 0.25), instance(2.0, 0.5, 0.1)],
            vec![instance(0.0, 0.3, 0.25), instance(0.0, 0.85, 0.25)],
        ],
        true,
    )?;
    let view = VisibilityView::new(std::array::from_fn(|i| {
        std::array::from_fn(|j| f32::from(i == j))
    }))?;
    let texture = TextureSlots::default().insert(());
    let draws = [0, 3].map(|first_vertex| Draw {
        first_vertex,
        vertex_count: 3,
        texture: Some(DrawTexture::DetailedMaterial {
            base_color: texture,
            metallic_roughness: texture,
            normal: texture,
            occlusion: texture,
            emissive: texture,
            samplers: [TextureSampler::default(); 5],
            separate_uvs: true,
        }),
        alpha: AlphaMode::Blend,
    });
    let visibility = VisibilityFrame::with_mesh(view, &mesh, &groups);
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &draws,
        lighting: None,
        visibility: Some(visibility),
    };
    frame.validate()?;
    assert_eq!(mesh.draw_group_ends(), [1, 2]);
    assert_eq!(groups.group_ends(), [2, 4]);
    assert_eq!(
        groups
            .with_moved_instances(groups.as_slice().to_vec())?
            .group_ends(),
        groups.group_ends()
    );
    let mut blend = IndexedBlend::default();
    blend.prepare(frame)?;
    assert_eq!(blend.visible_ids(), Some(&[0, 2, 3][..]));
    assert_eq!(
        blend
            .runs()
            .iter()
            .map(|run| (run.draw_index, run.first_instance, run.instance_count))
            .collect::<Vec<_>>(),
        [(1, 0, 1), (0, 1, 1), (1, 2, 1)]
    );
    assert_eq!(
        blend
            .instances()
            .iter()
            .map(|instance| instance.center_half_size[2])
            .collect::<Vec<_>>(),
        [0.3, 0.6, 0.85]
    );
    blend.prepare_for(frame, IndexedTransparency::Weighted)?;
    assert_eq!(
        blend
            .runs()
            .iter()
            .map(|run| (run.draw_index, run.first_instance, run.instance_count))
            .collect::<Vec<_>>(),
        [(0, 0, 1), (1, 1, 2)]
    );

    let incompatible = ResidentVisibilityInstances::new(groups.as_slice().to_vec())?;
    assert!(
        VisibilityFrame::with_mesh(view, &mesh, &incompatible)
            .validate()
            .is_err()
    );
    let mut merged = draws[0];
    merged.vertex_count = 6;
    assert!(
        Frame {
            draws: &[merged],
            ..frame
        }
        .validate()
        .is_err()
    );
    Ok(())
}
