use zeph_rhi::{
    ResidentVisibilityInstances, TextureFormat, TextureSampler, TextureUpload, VisibilityFrame,
    VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh, VisibilityView,
};

use super::debug::{self, BACKGROUND, REJECTED, RIGHT, STATIONARY, assert_palette};
use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_hdr_indexed_motion_keeps_history_by_source_slot() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let mut indirect = None;
    for compute in [true, false] {
        let limits = wgpu::Limits::default();
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits {
                    max_storage_buffers_per_shader_stage: if compute {
                        limits.max_storage_buffers_per_shader_stage
                    } else {
                        2
                    },
                    ..limits
                },
                ..Default::default()
            }))?;
        let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
        let images = [
            verify(&mut viewport, compute, false, false)?,
            verify(&mut viewport, compute, true, false)?,
        ];
        if compute {
            indirect = Some(images);
        } else {
            assert_eq!(indirect.as_ref(), Some(&images));
            assert_eq!(images[0], verify(&mut viewport, false, false, true)?);
            assert_eq!(images[1], verify(&mut viewport, false, true, true)?);
        }
    }
    println!(
        "{}: indirect, direct and wide-index HDR motion and shaded output matched",
        adapter.get_info().name
    );
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_hdr_indexed_motion_skips_empty_ranges_and_reuses_material() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
    let white = viewport.upload_texture(TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format: TextureFormat::Rgba8Unorm,
        mips: &[vec![255; 4]],
    })?;
    let material = DrawTexture::DetailedMaterial {
        base_color: white,
        metallic_roughness: white,
        normal: white,
        occlusion: white,
        emissive: white,
        samplers: [TextureSampler::default(); 5],
        separate_uvs: true,
    };
    let vertices = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]
        .map(|[x, y]| VisibilityMaterialVertex {
            position: [x, y, 0.0],
            uv: [(x + 1.0) * 0.5, (y + 1.0) * 0.5],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            color: [1.0; 4],
            emissive_occlusion: [0.0, 0.0, 0.0, 1.0],
            surface: [0.0, 1.0, 0.5, 2.0],
            ..Default::default()
        })
        .to_vec();
    let mesh = VisibilityMesh::new_authored(
        vertices,
        [0, 1, 2, 0, 2, 3].repeat(4),
        vec![vec![6, 6, 6], vec![6]],
    )?;
    let draws = [
        AlphaMode::Opaque,
        AlphaMode::Opaque,
        AlphaMode::Mask,
        AlphaMode::Opaque,
    ];
    let mut first_vertex = 0;
    let draws = draws.map(|alpha| {
        let draw = Draw {
            first_vertex,
            vertex_count: 6,
            texture: Some(material),
            alpha,
        };
        first_vertex += 6;
        draw
    });
    let pose = |x| VisibilityInstance {
        center_half_size: [x, 0.0, 0.50, 0.3],
        color: [1.0; 4],
    };
    let batch = ResidentVisibilityInstances::new_moving_authored_groups(vec![
        vec![pose(0.0)],
        vec![pose(1_000.0)],
    ])?;
    let frame = world(&[]);
    let uniforms = frame.lighting.unwrap().uniforms;
    let view = VisibilityView::with_eye(uniforms.camera_matrix, uniforms.eye)?;
    let frame = Frame {
        visibility: Some(VisibilityFrame::with_mesh(view, &mesh, &batch)),
        draws: &draws,
        ..frame
    };
    let report = submit(&mut viewport, frame, false)?;
    let diagnostics = report.diagnostics.unwrap();
    assert!(!diagnostics.gpu_visibility);
    assert!(
        diagnostics
            .passes
            .contains(&"HDR shade and indexed velocity")
    );
    assert_eq!(
        diagnostics.indexed_visibility.unwrap().hdr_camera_shade,
        Some(crate::IndexedShadeSubmission {
            submitted_ranges: 3,
            empty_ranges: 1,
            draw_calls: 3,
            prepass_draw_calls: 0,
            pipeline_binds: 2,
            material_binds: 2,
        })
    );
    Ok(())
}

fn verify(
    viewport: &mut WgpuViewport,
    compute: bool,
    ao: bool,
    wide: bool,
) -> Result<[Vec<u8>; 2]> {
    let upload = |viewport: &mut WgpuViewport, pixels: &[[u8; 4]]| {
        viewport.upload_texture(TextureUpload {
            extent: Extent {
                width: pixels.len() as u32,
                height: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &[pixels.as_flattened().to_vec()],
        })
    };
    let alpha = upload(viewport, &[[255, 255, 255, 0], [255; 4]])?;
    let white = upload(viewport, &[[255; 4]])?;
    let indices = [0, 1, 2, 0, 2, 3];
    let vertices = [[-1.0, -0.95], [-1.0, 1.0]]
        .into_iter()
        .zip([0.0, 0.04])
        .flat_map(|([low, high], z)| {
            [[-1.0, low], [1.0, low], [1.0, high], [-1.0, high]].map(|[x, y]| {
                VisibilityMaterialVertex {
                    position: [x, y, z],
                    uv: [(x + 1.0) * 0.5, 0.5],
                    normal_roughness: [0.0, 0.0, 1.0, 1.5],
                    color: [1.0; 4],
                    emissive_occlusion: [0.0, 0.0, 0.0, 1.0],
                    surface: [0.0, 1.0, 0.5, 2.0],
                    ..Default::default()
                }
            })
        })
        .collect();
    let indices = [indices, indices.map(|i| i + 4)].concat();
    let mesh = if wide {
        VisibilityMesh::new_authored(
            vertices,
            indices.into_iter().map(u32::from).collect(),
            vec![vec![6, 6]],
        )?
    } else {
        VisibilityMesh::new_textured(vertices, indices)?
    };
    let draws = [AlphaMode::Opaque, AlphaMode::Mask].map(|mode| Draw {
        first_vertex: if mode == AlphaMode::Mask { 6 } else { 0 },
        vertex_count: 6,
        texture: Some(DrawTexture::DetailedMaterial {
            base_color: if mode == AlphaMode::Mask {
                alpha
            } else {
                white
            },
            metallic_roughness: white,
            normal: white,
            occlusion: white,
            emissive: white,
            samplers: [TextureSampler::default(); 5],
            separate_uvs: true,
        }),
        alpha: mode,
    });
    let instance = |center_half_size, color| VisibilityInstance {
        center_half_size,
        color,
    };
    let start = [
        instance([-1.35, 0.0, 0.50, 0.17], [0.0, 1.0, 0.0, 1.0]),
        instance([0.0, 0.0, 0.18, 0.94], BLUE),
        instance([0.0, 0.0, 0.74, 0.23], RED),
    ];
    let mut end = start;
    end[0].center_half_size[0] = -0.80;
    end[2].center_half_size = [0.4375, 0.0, 0.74, 0.25];
    let resident = |instances: [_; 3]| {
        if wide {
            ResidentVisibilityInstances::new_moving_authored_groups(vec![instances.to_vec()])
        } else {
            ResidentVisibilityInstances::new_moving(instances.to_vec())
        }
    };
    let old_batch = resident(start)?;
    let new_batch = old_batch.with_moved_instances(end.to_vec())?;
    let replacement = resident(end)?;
    let mut frame = world(&[]);
    let uniforms = &mut frame.lighting.as_mut().unwrap().uniforms;
    uniforms.sun[3] = 3.0;
    if ao {
        uniforms.ao.settings = [0.55, 1.0, 0.0, 0.0];
    }
    let view = VisibilityView::with_eye(uniforms.camera_matrix, uniforms.eye)?;
    let base_frame = frame;
    let frame = |batch| Frame {
        visibility: Some(VisibilityFrame::with_mesh(view, &mesh, batch)),
        draws: &draws,
        ..frame
    };
    let expected = crate::IndexedShadeSubmission {
        submitted_ranges: 2,
        empty_ranges: 0,
        draw_calls: 2,
        prepass_draw_calls: 0,
        pipeline_binds: 2,
        material_binds: 2,
    };
    let ordinary_submission = viewport.draw_with_diagnostics(frame(&old_batch), 0)?;
    assert_eq!(
        ordinary_submission
            .indexed_visibility
            .unwrap()
            .hdr_camera_shade,
        Some(expected)
    );
    let ordinary = display(viewport)?;
    for samples in 1..=TEMPORAL_SAMPLES {
        let report = submit(viewport, frame(&old_batch), samples > 1)?;
        assert_eq!(report.samples, samples);
        let diagnostics = report.diagnostics.unwrap();
        assert_eq!(
            diagnostics.indexed_visibility.unwrap().hdr_camera_shade,
            Some(expected)
        );
        super::super::assert_prior_pose_upload(
            diagnostics.graph.unwrap(),
            "shade in linear HDR",
            "previous HDR instance poses",
            samples > 1,
        );
        assert_eq!(diagnostics.gpu_visibility, compute);
        assert!(
            diagnostics
                .passes
                .contains(&"HDR shade and indexed velocity"),
            "{:?}",
            diagnostics.passes
        );
        if samples == 1 {
            assert!(
                ordinary
                    .iter()
                    .zip(display(viewport)?)
                    .all(|(&a, b)| a.abs_diff(b) <= 1)
            );
        }
    }

    assert_eq!(
        submit(viewport, frame(&new_batch), true)?.samples,
        TEMPORAL_SAMPLES
    );
    let image = display(viewport)?;
    let history = color_history(viewport)?;
    for (name, point, channel, count) in [
        ("newly visible", [8, 32], 1, 0x3c00),
        ("disoccluded", [35, 32], 2, 0x3c00),
        ("cutout", [44, 32], 2, 0x4800),
        ("moving surface", [49, 32], 0, 0x4800),
    ] {
        let rgba = pixel(&image, EXTENT, point);
        assert!(
            rgba[channel] > rgba[(channel + 1) % 3] && rgba[channel] > rgba[(channel + 2) % 3],
            "{name}: {rgba:?}"
        );
        assert_eq!(history_pixel(&history, point)[3], count, "{name}");
    }

    assert_eq!(submit(viewport, frame(&replacement), true)?.samples, 1);
    assert_eq!(submit(viewport, frame(&replacement), true)?.samples, 2);
    assert_eq!(submit(viewport, frame(&replacement), false)?.samples, 1);

    let first = debug::render(viewport, frame(&old_batch), None, true, false)?;
    assert_palette(&first, [35, 32], REJECTED);
    assert_palette(&first, [63, 0], BACKGROUND);
    let still = debug::render(viewport, frame(&old_batch), None, true, true)?;
    assert_palette(&still, [35, 32], STATIONARY);
    let motion = debug::render(viewport, frame(&new_batch), None, true, true)?;
    assert_palette(&motion, [8, 32], REJECTED);
    assert_palette(&motion, [35, 32], REJECTED);
    assert_palette(&motion, [44, 32], STATIONARY);
    assert_palette(&motion, [49, 32], RIGHT);
    let replaced = debug::render(viewport, frame(&replacement), None, true, false)?;
    assert_palette(&replaced, [49, 32], REJECTED);
    assert_eq!(submit(viewport, frame(&replacement), true)?.samples, 1);
    if wide {
        let distant = VisibilityView::with_eye(*view.clip_from_world(), [8.0, 0.0, 1.0, 1.0])?;
        let nearby = VisibilityView::with_eye(*view.clip_from_world(), [0.4375, 0.0, 0.74, 1.0])?;
        for keep_motion_slots in [false, true] {
            let batch = if keep_motion_slots {
                resident(end)?
            } else {
                ResidentVisibilityInstances::new_authored_groups(vec![end.to_vec()])?
            }
            .with_camera_distances(vec![None, None, Some(0.6)])?;
            let make = |view| Frame {
                visibility: Some(VisibilityFrame::with_mesh(view, &mesh, &batch)),
                draws: &draws,
                ..base_frame
            };
            debug::render(viewport, make(distant), None, true, false)?;
            let arrived = debug::render(viewport, make(nearby), None, true, true)?;
            assert_palette(&arrived, [49, 32], REJECTED);
            assert_palette(&arrived, [35, 32], STATIONARY);
            let still = debug::render(viewport, make(nearby), None, true, true)?;
            assert_palette(&still, [49, 32], STATIONARY);
            let departed = debug::render(viewport, make(distant), None, true, true)?;
            assert_palette(&departed, [49, 32], REJECTED);
            let mut full = batch.clone();
            assert!(full.set_camera_distance_filter(false));
            let full_frame = Frame {
                visibility: Some(VisibilityFrame::with_mesh(distant, &mesh, &full)),
                ..make(distant)
            };
            let switched = debug::render(viewport, full_frame, None, true, false)?;
            assert_palette(&switched, [49, 32], REJECTED);
            let settled = debug::render(viewport, full_frame, None, true, true)?;
            assert_palette(&settled, [49, 32], STATIONARY);
        }
    }
    Ok([image, motion])
}
