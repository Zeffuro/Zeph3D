use zeph_rhi::{IndexedTransparency, ResidentVisibilityInstances};

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_indexed_motion_keeps_history_by_source_slot() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let info = adapter.get_info();
    if !adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::VERTEX_STORAGE)
    {
        println!(
            "{}: indexed pose readback requires vertex storage",
            info.name
        );
        return Ok(());
    }
    let mut direct = None;
    for compute in [false, true] {
        let mut limits = wgpu::Limits::default();
        if !compute {
            limits.max_storage_buffers_per_shader_stage = 2;
        }
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: limits,
                ..Default::default()
            }))?;
        if compute && crate::visibility::capacity(&adapter, &device) < 3 {
            println!("{}: indirect visibility unavailable", info.name);
            break;
        }
        let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
        let plain = VisibilityMesh::new(
            QUAD.map(|[x, y]| [x, y, 0.0, 1.0]).to_vec(),
            INDICES.to_vec(),
        )?;
        let (masked, draws) = masked_mesh(&mut viewport, false)?;
        let plain = verify(&mut viewport, &plain, &[], compute)?;
        let masked = verify(&mut viewport, &masked, &draws, compute)?;
        let glass = verify_glass(&mut viewport, &masked, compute)?;
        let images = (plain, masked, glass);
        if compute {
            assert!(
                direct.as_ref() == Some(&images),
                "direct/indirect image or history mismatch"
            );
            println!(
                "{} ({}): direct and indirect indexed LDR display and history matched, including glass composition",
                info.name,
                info.backend.to_str()
            );
        } else {
            direct = Some(images);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_ldr_indexed_motion_debug_reprojects_visible_surfaces() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let info = adapter.get_info();
    if !adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::VERTEX_STORAGE)
    {
        println!(
            "{}: indexed pose readback requires vertex storage",
            info.name
        );
        return Ok(());
    }

    let mut direct = None;
    for compute in [false, true] {
        let mut limits = wgpu::Limits::default();
        if !compute {
            limits.max_storage_buffers_per_shader_stage = 2;
        }
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: limits,
                ..Default::default()
            }))?;
        if compute && crate::visibility::capacity(&adapter, &device) < 3 {
            println!("{}: indirect visibility unavailable", info.name);
            break;
        }
        let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
        let images = verify_motion_debug(&mut viewport, compute)?;
        if compute {
            assert!(
                direct.as_ref() == Some(&images),
                "direct/indirect motion debug mismatch"
            );
            println!(
                "{} ({}): direct and indirect indexed LDR motion debug matched",
                info.name,
                info.backend.to_str()
            );
        } else {
            direct = Some(images);
        }
    }
    Ok(())
}

fn verify_motion_debug(viewport: &mut WgpuViewport, compute: bool) -> Result<[Vec<u8>; 4]> {
    const BACKGROUND: [u8; 4] = [18, 20, 26, 255];
    const REJECTED: [u8; 4] = [230, 36, 153, 255];
    const STATIONARY: [u8; 4] = [128, 128, 128, 255];
    let (mesh, draws) = masked_mesh(viewport, false)?;
    let view = VisibilityView::new(IDENTITY)?;
    let [initial, moving, replaced] = moving_batches(view)?;
    let frame = |view, batch| indexed(VisibilityFrame::with_mesh(view, &mesh, batch), &draws);
    let initial_frame = frame(view, &initial);

    let report = submit(viewport, initial_frame, true)?;
    assert_eq!(report.samples, 1);
    assert_eq!(report.diagnostics.unwrap().gpu_visibility, compute);
    assert_eq!(submit(viewport, initial_frame, true)?.samples, 2);

    let first = motion_debug(viewport, initial_frame, true, false)?;
    assert_motion_pixel(&first, [0, 0], BACKGROUND);
    assert_motion_pixel(&first, [35, 32], REJECTED);
    let still = motion_debug(viewport, initial_frame, true, true)?;
    assert_motion_pixel(&still, [35, 32], STATIONARY);
    assert!(motion_debug(viewport, initial_frame, true, true)? == still);

    let motion = motion_debug(viewport, frame(view, &moving), true, true)?;
    assert_motion_pixel(&motion, [8, 32], REJECTED);
    assert_motion_pixel(&motion, [35, 32], REJECTED);
    assert_motion_pixel(&motion, [44, 32], STATIONARY);
    assert_motion_pixel(&motion, [49, 32], [255, 128, 128, 255]);

    let mut camera = IDENTITY;
    camera[3][0] = -0.0625;
    camera[3][1] = 0.0625;
    let nudged = VisibilityView::new(camera)?;
    let camera_motion = motion_debug(viewport, frame(nudged, &moving), true, true)?;
    assert_motion_pixel(&camera_motion, [47, 30], [32, 32, 128, 255]);

    let replaced_frame = frame(nudged, &replaced);
    let replacement = motion_debug(viewport, replaced_frame, true, false)?;
    assert_motion_pixel(&replacement, [47, 30], REJECTED);
    let still_replaced = motion_debug(viewport, replaced_frame, true, true)?;
    assert_motion_pixel(&still_replaced, [47, 30], STATIONARY);
    assert!(motion_debug(viewport, replaced_frame, false, false)? == replacement);
    assert_eq!(submit(viewport, replaced_frame, true)?.samples, 1);
    assert_eq!(submit(viewport, replaced_frame, true)?.samples, 2);
    assert!(motion_debug(viewport, replaced_frame, true, false)? == replacement);

    let (glass_mesh, glass_draws) = masked_mesh(viewport, true)?;
    for mode in [IndexedTransparency::Sorted, IndexedTransparency::Weighted] {
        let glass_frame = |batch| {
            indexed(
                VisibilityFrame::with_mesh(view, &glass_mesh, batch).with_transparency(mode),
                &glass_draws,
            )
        };
        assert!(motion_debug(viewport, glass_frame(&initial), false, false)? == first);
        assert!(
            motion_debug(viewport, glass_frame(&moving), true, true)? == motion,
            "{mode:?} glass changed rendered motion"
        );
    }
    Ok([first, still, motion, camera_motion])
}

fn motion_debug(
    viewport: &mut WgpuViewport,
    frame: Frame<'_>,
    continuous: bool,
    history: bool,
) -> Result<Vec<u8>> {
    assert_eq!(
        viewport.draw_ldr_motion_debug(frame, &[], continuous)?,
        Some(history)
    );
    display(viewport)
}

fn assert_motion_pixel(image: &[u8], point: [u32; 2], expected: [u8; 4]) {
    let actual = pixel(image, EXTENT, point);
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(actual, expected)| actual.abs_diff(expected) <= 1),
        "pixel {point:?} expected {expected:?}, got {actual:?}"
    );
}

fn masked_mesh(viewport: &mut WgpuViewport, glass: bool) -> Result<(VisibilityMesh, Vec<Draw>)> {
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
    let normal = upload(viewport, &[[128, 128, 255, 255]])?;
    // Keep an opaque range in the same indirect submission while probing the mask at mid-height.
    let ranges = [
        (-0.95, 0.0, AlphaMode::Opaque),
        (1.0, 0.04, AlphaMode::Mask),
        (1.0, 0.02, AlphaMode::Blend),
    ];
    let ranges = &ranges[..2 + usize::from(glass)];
    let mesh = VisibilityMesh::new_textured(
        ranges
            .iter()
            .flat_map(|&(top, z, mode)| {
                QUAD.map(|[x, y]| VisibilityMaterialVertex {
                    position: [x, -1.0 + (y + 1.0) * (top + 1.0) * 0.5, z],
                    uv: [(x + 1.0) * 0.5, 0.5],
                    normal_roughness: [0.0, 0.0, 1.0, 1.5],
                    color: [
                        1.0,
                        1.0,
                        1.0,
                        if mode == AlphaMode::Blend { 0.25 } else { 1.0 },
                    ],
                    emissive_occlusion: [0.0, 0.0, 0.0, 1.0],
                    surface: [0.0, 1.0, 0.5, 2.0],
                    ..Default::default()
                })
            })
            .collect(),
        (0..ranges.len() as u16)
            .flat_map(|range| INDICES.map(|i| i + range * 4))
            .collect(),
    )?;
    let draws = ranges
        .iter()
        .enumerate()
        .map(|(range, &(_, _, mode))| Draw {
            first_vertex: range as u32 * 6,
            vertex_count: 6,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: if mode == AlphaMode::Mask {
                    alpha
                } else {
                    white
                },
                metallic_roughness: white,
                normal,
                occlusion: white,
                emissive: white,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
            alpha: mode,
        })
        .collect();
    Ok((mesh, draws))
}

fn moving_batches(view: VisibilityView) -> Result<[ResidentVisibilityInstances; 3]> {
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
    assert!(!view.contains(&start[0]) && view.contains(&end[0]));
    let initial = ResidentVisibilityInstances::new_moving(start.to_vec())?;
    let moving = initial.with_moved_instances(end.to_vec())?;
    let replaced = ResidentVisibilityInstances::new_moving(end.to_vec())?;
    Ok([initial, moving, replaced])
}

fn verify(
    viewport: &mut WgpuViewport,
    mesh: &VisibilityMesh,
    draws: &[Draw],
    compute: bool,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let view = VisibilityView::new(IDENTITY)?;
    let [initial, moving, replaced] = moving_batches(view)?;
    let frame = |batch| indexed(VisibilityFrame::with_mesh(view, mesh, batch), draws);
    let indices_per_instance = INDICES.len() * draws.len().max(1);

    viewport.draw(frame(&initial))?;
    let ordinary = display(viewport)?;
    for samples in 1..=TEMPORAL_SAMPLES {
        let report = submit(viewport, frame(&initial), samples > 1)?;
        assert_eq!(report.samples, samples);
        if samples == 1 {
            assert!(
                ordinary
                    .iter()
                    .zip(display(viewport)?)
                    .all(|(&a, b)| a.abs_diff(b) <= 1)
            );
        }
        let diagnostics = report.diagnostics.unwrap();
        super::super::assert_prior_pose_upload(
            diagnostics.graph.unwrap(),
            "Temporal raster",
            "previous indexed instance poses",
            samples > 1,
        );
        assert_eq!(diagnostics.gpu_visibility, compute);
        assert_eq!(diagnostics.visibility_candidates, Some(3));
        assert_eq!(
            diagnostics.vertices,
            (!compute).then_some(2 * indices_per_instance + 6)
        );
    }
    assert_eq!(sample_count(&color_history(viewport)?, [35, 32]), 0x4800);

    let report = submit(viewport, frame(&moving), true)?;
    assert_eq!(report.samples, TEMPORAL_SAMPLES);
    let diagnostics = report.diagnostics.unwrap();
    assert!(
        diagnostics
            .passes
            .contains(&"Temporal raster and indexed velocity"),
        "{:?}",
        diagnostics.passes
    );
    assert_eq!(diagnostics.gpu_visibility, compute);
    assert_eq!(
        diagnostics.vertices,
        (!compute).then_some(3 * indices_per_instance + 6)
    );
    let image = display(viewport)?;
    let history = color_history(viewport)?;
    let masked = !draws.is_empty();
    for (name, x, channel, count) in [
        ("entering slot", 8, 1, 0x3c00),
        ("disoccluded background", 35, 2, 0x3c00),
        ("moving surface", 49, 0, 0x4800),
        (
            "left side of moving surface",
            44,
            if masked { 2 } else { 0 },
            0x4800,
        ),
    ] {
        let point = [x, 32];
        let rgba = pixel(&image, EXTENT, point);
        assert!(
            rgba[channel] > rgba[(channel + 1) % 3] && rgba[channel] > rgba[(channel + 2) % 3],
            "{name}: {rgba:?}"
        );
        assert_eq!(rgba[3], 255, "{name}");
        assert_eq!(sample_count(&history, point), count, "{name}");
    }

    assert_eq!(submit(viewport, frame(&replaced), true)?.samples, 1);
    assert_eq!(sample_count(&color_history(viewport)?, [49, 32]), 0x3c00);
    assert_eq!(submit(viewport, frame(&replaced), true)?.samples, 2);
    assert_eq!(sample_count(&color_history(viewport)?, [49, 32]), 0x4000);
    assert_eq!(submit(viewport, frame(&replaced), false)?.samples, 1);
    assert_eq!(sample_count(&color_history(viewport)?, [49, 32]), 0x3c00);
    Ok((image, history))
}

fn verify_glass(
    viewport: &mut WgpuViewport,
    (masked_image, masked_history): &(Vec<u8>, Vec<u8>),
    compute: bool,
) -> Result<[(IndexedTransparency, Vec<u8>); 2]> {
    use IndexedTransparency::{Sorted, Weighted};

    let (mesh, draws) = masked_mesh(viewport, true)?;
    let view = VisibilityView::new(IDENTITY)?;
    let [initial, moving, _] = moving_batches(view)?;
    let mut results = [(Sorted, Vec::new()), (Weighted, Vec::new())];
    for (mode, image) in &mut results {
        let requested = *mode;
        let frame = |batch| {
            indexed(
                VisibilityFrame::with_mesh(view, &mesh, batch).with_transparency(requested),
                &draws,
            )
        };
        for samples in 1..=TEMPORAL_SAMPLES {
            let report = submit(viewport, frame(&initial), samples > 1)?;
            assert_eq!(report.samples, samples);
            assert_eq!(report.diagnostics.unwrap().indexed_blend_instances, Some(2));
        }
        let report = submit(viewport, frame(&moving), true)?;
        assert_eq!(report.samples, TEMPORAL_SAMPLES);
        let diagnostics = report.diagnostics.unwrap();
        assert_eq!(diagnostics.gpu_visibility, compute);
        assert_eq!(diagnostics.indexed_blend_instances, Some(3));
        *mode = diagnostics.indexed_transparency.unwrap();
        let fullscreen = if *mode == Weighted { 9 } else { 6 };
        assert_eq!(
            diagnostics.vertices,
            (!compute).then_some(3 * 3 * INDICES.len() + fullscreen)
        );
        assert!(
            diagnostics
                .passes
                .contains(&"Temporal raster and indexed velocity")
        );
        if requested == Sorted {
            assert_eq!(*mode, Sorted);
        } else if *mode == Sorted {
            println!("weighted indexed LDR transparency unavailable; checked sorted fallback");
        }
        assert_eq!(diagnostics.weighted_attachment_bytes > 0, *mode == Weighted);
        assert!(
            color_history(viewport)? == *masked_history,
            "{requested:?} glass changed history"
        );
        *image = display(viewport)?;
        let at = |bytes, x| pixel(bytes, EXTENT, [x, 32]);
        assert!(
            at(image, 44)[0] > at(masked_image, 44)[0],
            "{requested:?} glass is visible through the mask hole"
        );
        assert_eq!(
            at(image, 49),
            at(masked_image, 49),
            "{requested:?} glass is occluded by the mask"
        );
    }
    Ok(results)
}

fn color_history(viewport: &WgpuViewport) -> Result<Vec<u8>> {
    let state = viewport.temporal.as_ref().unwrap();
    readback(viewport, &state.history[state.write ^ 1].color, 8)
}

fn sample_count(history: &[u8], [x, y]: [u32; 2]) -> u16 {
    let offset = ((y * EXTENT.width + x) * 8 + 6) as usize;
    u16::from_le_bytes(history[offset..offset + 2].try_into().unwrap())
}
