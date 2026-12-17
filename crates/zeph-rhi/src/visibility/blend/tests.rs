use bytemuck::Zeroable;

use crate::{
    AuthoredVertexStream, DrawTexture, IndexedShadowCasters, LightingFrame, LightingUniforms,
    TextureSampler, TextureSlots, VisibilityFrame, VisibilityMaterialVertex, VisibilityView,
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
fn authored_blend_centers_follow_dirty_vertices_and_changed_indices() -> Result<()> {
    let groups = vec![vec![3]; 3];
    let base = VisibilityMesh::new_authored(
        [plane(0.0), plane(-0.6), plane(0.6)].concat(),
        (0..9).collect(),
        groups.clone(),
    )?;
    let resident =
        ResidentVisibilityInstances::new_authored_groups(vec![vec![instance(0.0, 0.5, 0.4)]; 3])?;
    let texture = TextureSlots::default().insert(());
    let alphas = [AlphaMode::Opaque, AlphaMode::Blend, AlphaMode::Blend];
    let draws = std::array::from_fn::<_, 3, _>(|index| Draw {
        first_vertex: index as u32 * 3,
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
        alpha: alphas[index],
    });
    let view = VisibilityView::new([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])?;
    let prepare = |blend: &mut IndexedBlend, mesh: &VisibilityMesh| {
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &draws,
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: Some(VisibilityFrame::with_mesh(view, mesh, &resident)),
        };
        frame.validate()?;
        blend.prepare(frame)
    };
    let mut cached = IndexedBlend::default();
    prepare(&mut cached, &base)?;

    let mut vertices = AuthoredVertexStream::default();
    for vertex in plane(0.2) {
        vertices.push(vertex)?;
    }
    vertices.append_from_mesh(&base, 3..9)?;
    let opaque_edit =
        VisibilityMesh::from_authored_stream_reusing_indices(vertices, &base, groups.clone())?;
    assert!(cached.ranges.iter().all(|range| {
        range
            .geometry
            .is_retained(opaque_edit.authored_vertex_copies(&base).unwrap())
    }));
    prepare(&mut cached, &opaque_edit)?;
    assert_eq!(
        cached
            .runs()
            .iter()
            .map(|run| run.draw_index)
            .collect::<Vec<_>>(),
        [1, 2]
    );

    let mut vertices = AuthoredVertexStream::default();
    vertices.append_from_mesh(&opaque_edit, 0..3)?;
    for vertex in plane(0.8) {
        vertices.push(vertex)?;
    }
    vertices.append_from_mesh(&opaque_edit, 6..9)?;
    let blend_edit = VisibilityMesh::from_authored_stream_reusing_indices(
        vertices,
        &opaque_edit,
        groups.clone(),
    )?;
    prepare(&mut cached, &blend_edit)?;
    assert_eq!(
        cached
            .runs()
            .iter()
            .map(|run| run.draw_index)
            .collect::<Vec<_>>(),
        [2, 1]
    );

    let mut vertices = AuthoredVertexStream::default();
    vertices.append_from_mesh(&blend_edit, 0..9)?;
    let reindexed =
        VisibilityMesh::from_authored_stream(vertices, vec![0, 1, 2, 6, 7, 8, 3, 4, 5], groups)?;
    prepare(&mut cached, &reindexed)?;
    assert_eq!(
        cached
            .runs()
            .iter()
            .map(|run| run.draw_index)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    let mut cold = IndexedBlend::default();
    prepare(&mut cold, &reindexed)?;
    assert_eq!(cached.runs(), cold.runs());
    assert_eq!(cached.ranges[0].geometry.vertices, 6..9);
    Ok(())
}

#[test]
fn authored_visibility_compacts_wide_groups_for_blending_and_shadows() -> Result<()> {
    let group_count = 40;
    let high_index = 65_536;
    let triangle = plane(0.0);
    let mut vertices = vec![triangle[0]; high_index];
    vertices.extend(triangle);
    let indices = [
        high_index as u32,
        high_index as u32 + 1,
        high_index as u32 + 2,
    ]
    .repeat(group_count);
    let mesh = VisibilityMesh::new_authored(vertices, indices.clone(), vec![vec![3]; group_count])?;
    assert_eq!(mesh.wide_indices(), Some(indices.as_slice()));
    assert_eq!(mesh.index_count(), indices.len());
    assert_eq!(
        mesh.index_bytes(),
        bytemuck::cast_slice::<u32, u8>(&indices)
    );
    assert_eq!(mesh.draw_group(group_count - 1), group_count - 1);
    assert_eq!(mesh.lod_errors_for_group(group_count - 1).len(), 0);

    let mut groups = vec![vec![]; group_count];
    groups[0] = vec![instance(4.0, 0.5, 0.1)];
    groups[group_count - 1] = vec![instance(0.0, 0.4, 0.1), instance(0.0, 0.6, 0.1)];
    assert!(ResidentVisibilityInstances::new_grouped(groups.clone(), false).is_err());
    let resident = ResidentVisibilityInstances::new_authored_groups(groups)?;
    assert!(!resident.has_motion_slots());
    let original = resident.group_ranges(None).unwrap();
    assert_eq!(original.range(0), 0..1);
    assert_eq!(original.range(group_count - 1), 1..3);
    let compact = resident.group_ranges(Some(&[1, 2])).unwrap();
    assert_eq!(compact.range(0), 0..0);
    assert_eq!(compact.range(group_count - 1), 0..2);

    let handle = TextureSlots::default().insert(());
    let draws: Vec<_> = (0..group_count)
        .map(|group| Draw {
            first_vertex: group as u32 * 3,
            vertex_count: 3,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: handle,
                metallic_roughness: handle,
                normal: handle,
                occlusion: handle,
                emissive: handle,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
            alpha: if group + 1 == group_count {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            },
        })
        .collect();
    let clip = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(VisibilityFrame::with_mesh(
            VisibilityView::new(clip)?,
            &mesh,
            &resident,
        )),
    };
    frame.validate()?;
    let mut blend = IndexedBlend::default();
    blend.prepare(frame)?;
    assert_eq!(blend.visible_ids(), Some(&[1, 2][..]));
    assert_eq!(
        blend.runs(),
        [IndexedBlendRun {
            draw_index: group_count - 1,
            first_instance: 0,
            instance_count: 2
        }]
    );

    let mut casters = IndexedShadowCasters::default();
    let lighting = LightingFrame {
        radiance_3d: None,
        material_decals: None,
        environment: None,
        vertices: &[],
        uniforms: LightingUniforms {
            light_matrix: clip,
            sun: [0.0, 1.0, 0.0, 1.0],
            ..LightingUniforms::zeroed()
        },
    };
    casters.prepare(&resident, &lighting);
    let shadow = casters.tile(0).unwrap();
    assert_eq!(shadow.instances.len(), 2);
    assert_eq!(shadow.group_ranges.unwrap().range(group_count - 1), 0..2);
    let caster_poses: Vec<_> = shadow
        .instances
        .iter()
        .map(|instance| instance.center_half_size)
        .collect();
    let moving = resident.with_motion_partition([1, 2])?;
    let hidden = moving.with_inactive_slots(&[1, 2])?;
    let with_resident = |resident| Frame {
        visibility: Some(VisibilityFrame::with_mesh(
            VisibilityView::new(clip).unwrap(),
            &mesh,
            resident,
        )),
        ..frame
    };
    for mode in [IndexedTransparency::Sorted, IndexedTransparency::Weighted] {
        blend.prepare_for(with_resident(&moving), mode)?;
        assert_eq!(blend.visible_ids(), Some(&[1, 2][..]));
        let current = with_resident(&moving);
        for (mask, ids) in [
            (&[false, true, false][..], &[2][..]),
            (&[false, false, true][..], &[1][..]),
            (&[][..], &[1, 2][..]),
        ] {
            let batch = current.visibility.unwrap().with_camera_occlusion(mask);
            blend.prepare_for(
                Frame {
                    visibility: Some(batch),
                    ..current
                },
                mode,
            )?;
            assert_eq!(blend.visible_ids(), Some(ids));
        }
        blend.prepare_for(with_resident(&hidden), mode)?;
        assert_eq!(blend.visible_ids(), Some(&[][..]));
        assert!(blend.runs().is_empty());
    }
    let thinned = resident
        .clone()
        .with_camera_distances(vec![None, Some(0.5), None])?;
    let camera = |eye| VisibilityView::with_eye(clip, eye);
    for (eye, ids) in [
        ([1.0, 0.0, 0.4, 1.0], &[2][..]),
        ([0.0, 0.0, 0.4, 1.0], &[1, 2][..]),
    ] {
        blend.prepare(Frame {
            visibility: Some(VisibilityFrame::with_mesh(camera(eye)?, &mesh, &thinned)),
            ..frame
        })?;
        assert_eq!(blend.visible_ids(), Some(ids));
    }
    casters.prepare(&thinned, &lighting);
    assert!(
        casters
            .tile(0)
            .unwrap()
            .instances
            .iter()
            .map(|instance| instance.center_half_size)
            .eq(caster_poses)
    );
    Ok(())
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
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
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
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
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
