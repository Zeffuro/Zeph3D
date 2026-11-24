use zeph_rhi::{
    DrawTexture, MaterialDetailVertex, MaterialUvVertex, TEMPORAL_BLEND_PASSES, TEMPORAL_PASSES,
    TextureAddressMode, TextureFormat, TextureHandle, TextureSampler, TextureUpload,
};

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_materials_preserve_masks_and_composite_sorted_glass() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let info = device.adapter_info();
    println!("{} ({})", info.name, info.backend.to_str());
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
    let mask = upload(&mut viewport, &[[255, 255, 255, 0], [255; 4]])?;
    let white = upload(&mut viewport, &[[255; 4]])?;
    let packed = upload(&mut viewport, &[[255, 255, 0, 255], [255; 4]])?;
    let normal = upload(&mut viewport, &[[128, 128, 255, 255]])?;
    let black = upload(&mut viewport, &[[0, 0, 0, 255]])?;
    let emission = upload(&mut viewport, &[[0, 255, 0, 255], [0, 0, 0, 255]])?;
    let repeat = TextureSampler {
        address_u: TextureAddressMode::Repeat,
        ..Default::default()
    };

    for (detailed, separate_uvs) in [(false, false), (false, true), (true, false), (true, true)] {
        let surface = |base_color, emissive| {
            if detailed {
                DrawTexture::DetailedMaterial {
                    base_color,
                    metallic_roughness: packed,
                    normal,
                    occlusion: white,
                    emissive,
                    samplers: [repeat; 5],
                    separate_uvs,
                }
            } else {
                DrawTexture::Material {
                    base_color,
                    metallic_roughness: packed,
                    samplers: [repeat; 2],
                    separate_uvs,
                }
            }
        };
        let mut scene = Geometry::new(EXTENT);
        scene.quad([0.0, 0.0, 64.0, 64.0], 0.2, BLUE, [0.0; 2]);
        material_quad(&mut scene, [8.0, 8.0, 24.0, 30.0], 0.8, [1.0; 4], 1.25);
        material_quad(&mut scene, [24.0, 8.0, 40.0, 30.0], 0.8, [1.0; 4], 1.75);
        material_quad(
            &mut scene,
            [46.0, 8.0, 58.0, 22.0],
            0.7,
            [0.6, 0.4, 0.3, 1.0],
            0.75,
        );
        material_quad(
            &mut scene,
            [16.0, 15.0, 54.0, 51.0],
            0.6,
            [0.0, 1.0, 0.0, 0.5],
            0.25,
        );
        material_quad(
            &mut scene,
            [16.0, 15.0, 54.0, 51.0],
            0.4,
            [1.0, 0.0, 0.0, 0.5],
            0.25,
        );
        let draws = [
            draw(0, 6, AlphaMode::Opaque, None),
            draw(6, 12, AlphaMode::Coverage, Some(surface(mask, black))),
            draw(18, 6, AlphaMode::Opaque, Some(surface(white, emission))),
            draw(30, 6, AlphaMode::Blend, Some(surface(white, black))),
            draw(24, 6, AlphaMode::Blend, Some(surface(white, black))),
        ];
        let details = vec![
            MaterialDetailVertex {
                tangent: [1.0, 0.0, 0.0, 1.0],
                emissive_occlusion: [1.0, 1.0, 1.0, 1.0],
                normal_scale: 1.0,
                alpha_cutoff: 0.5,
            };
            scene.vertices.len()
        ];
        let uvs = vec![
            MaterialUvVertex {
                metallic_roughness: [0.25, 0.5],
                normal: [0.25, 0.5],
                occlusion: [0.25, 0.5],
                emissive: [1.25, 0.5],
            };
            scene.vertices.len()
        ];
        let frame = |draws, count| Frame {
            vertices: &scene.vertices[..count],
            material_details: &details[..count],
            material_uvs: if separate_uvs { &uvs[..count] } else { &[] },
            ..scene.frame(draws)
        };
        let count = scene.vertices.len();
        let current = frame(&draws, count);
        viewport.draw(current)?;
        let ordinary = display(&viewport)?;
        let report = viewport
            .draw_temporal(current, &scene.motion, false, Some(1))?
            .context("temporal material frame was unavailable")?;
        assert_eq!(report.samples, 1);
        let report = report.diagnostics.unwrap();
        assert_eq!(report.passes, TEMPORAL_BLEND_PASSES);
        assert_eq!(report.draw_calls, draws.len() + 2);
        assert_eq!(report.vertices, Some(count + 6));
        assert_eq!(report.textured_draw_calls, 4);
        assert_eq!(report.masked_draw_calls, 1);
        assert_eq!(report.alpha_coverage_draw_calls, 0);
        assert_eq!(report.blended_draw_calls, 2);

        let first = display(&viewport)?;
        let probes = [[12, 12], [20, 20], [28, 20], [52, 12], [50, 42]];
        for at in probes {
            near(pixel(&first, EXTENT, at), pixel(&ordinary, EXTENT, at));
        }
        let [hole, glass_through_hole, barrier, solid, glass] =
            probes.map(|at| pixel(&first, EXTENT, at));
        assert_eq!(hole, [0, 0, 255, 255]);
        assert_eq!(glass_through_hole, glass);
        assert_ne!(barrier, hole);
        assert!(
            glass[1] > glass[0] && glass[0] > 45 && glass[2] > 125,
            "{glass:?}"
        );
        if detailed && separate_uvs {
            assert_eq!(solid[1], 255, "{solid:?}");
        } else {
            assert!(solid[1] < 160, "{solid:?}");
        }
        println!(
            "detailed={detailed} separate UVs={separate_uvs}: mask {hole:?}/{barrier:?}, solid {solid:?}, sorted glass {glass:?}"
        );

        for samples in 2..=TEMPORAL_SAMPLES {
            assert_eq!(
                viewport
                    .draw_temporal(current, &scene.motion, true, None)?
                    .unwrap()
                    .samples,
                samples
            );
        }
        let temporal = viewport.temporal.as_ref().unwrap();
        let history = readback(&viewport, &temporal.history[temporal.write ^ 1].color, 8)?;
        let glass_offset = ((42 * EXTENT.width + 50) * 8) as usize;
        let history_pixel = &history[glass_offset..glass_offset + 8];
        assert_eq!(history_pixel, &[0, 0, 0, 0, 0, 0x3c, 0, 0x48]);

        let mut reversed = draws;
        reversed.swap(3, 4);
        let reverse = frame(&reversed, count);
        viewport.draw_temporal(reverse, &scene.motion, true, None)?;
        let reversed_glass = pixel(&display(&viewport)?, EXTENT, [50, 42]);
        assert!(
            reversed_glass[0] > reversed_glass[1] && reversed_glass[1] > 45,
            "{reversed_glass:?}"
        );

        let report = viewport
            .draw_temporal(frame(&draws[..3], 24), &scene.motion[..24], true, Some(2))?
            .unwrap();
        assert_eq!(report.samples, TEMPORAL_SAMPLES);
        assert_eq!(report.diagnostics.unwrap().passes, TEMPORAL_PASSES);
        assert_eq!(pixel(&display(&viewport)?, EXTENT, [50, 42]), hole);

        let report = viewport
            .draw_ldr_motion_debug_with_diagnostics(current, &scene.motion, true, Some(3))?
            .unwrap();
        assert_eq!(report.samples, 1);
        let diagnostics = report.diagnostics.unwrap();
        assert_eq!(diagnostics.blended_draw_calls, 0);
        assert_eq!(diagnostics.draw_calls, 4);
        let graph = diagnostics.graph.unwrap();
        let [_, raster, display_pass] = graph.passes() else {
            panic!("expected upload, raster and display");
        };
        assert_eq!(display_pass.name(), zeph_rhi::MOTION_DISPLAY_PASS);
        assert_eq!(display_pass.reads().len(), 2);
        assert!(display_pass.reads().iter().all(|(id, usage)| {
            *usage == zeph_rhi::Usage::Sampled
                && raster.writes().iter().any(|(output, _)| output == id)
        }));
        near(
            pixel(&display(&viewport)?, EXTENT, [28, 20]),
            [230, 36, 153, 255],
        );
        let mut motion = scene.motion.clone();
        for vertex in &mut motion[6..24] {
            vertex.previous_clip[0] -= 4.0 / EXTENT.width as f32;
        }
        for vertex in &mut motion[24..] {
            vertex.history_valid = 0;
        }
        assert_eq!(
            viewport.draw_ldr_motion_debug(current, &motion, true)?,
            Some(true)
        );
        let diagnostic = display(&viewport)?;
        for at in [[20, 20], [50, 42]] {
            near(pixel(&diagnostic, EXTENT, at), [128, 128, 128, 255]);
        }
        for at in [[28, 20], [52, 12]] {
            near(pixel(&diagnostic, EXTENT, at), [223, 128, 128, 255]);
        }
        assert_eq!(
            viewport
                .draw_temporal(current, &scene.motion, true, None)?
                .unwrap()
                .samples,
            1
        );
    }
    println!(
        "both glass colors survived reverse submission order and neither appeared in color history"
    );
    check_jitter_aligned_glass(&mut viewport, white)?;
    Ok(())
}

fn check_jitter_aligned_glass(viewport: &mut WgpuViewport, white: TextureHandle) -> Result<()> {
    let mut scene = Geometry::new(EXTENT);
    scene.quad([0.0, 0.0, 64.0, 64.0], 0.2, BLUE, [0.0; 2]);
    let bounds = [26.375, 11.625, 48.375, 40.625];
    scene.quad(bounds, 0.8, RED, [0.0; 2]);
    material_quad(&mut scene, bounds, 0.6, [0.0, 1.0, 0.0, 0.5], 0.25);
    let draws = [
        draw(0, 6, AlphaMode::Opaque, None),
        draw(6, 6, AlphaMode::Opaque, None),
        draw(
            12,
            6,
            AlphaMode::Blend,
            Some(DrawTexture::Material {
                base_color: white,
                metallic_roughness: white,
                samplers: Default::default(),
                separate_uvs: false,
            }),
        ),
    ];
    let solid = Frame {
        vertices: &scene.vertices[..12],
        ..scene.frame(&draws[..2])
    };
    let mut references = Vec::new();
    for phase in 0..TEMPORAL_SAMPLES {
        viewport
            .draw_temporal(solid, &scene.motion[..12], phase != 0, None)?
            .context("temporal solid frame was unavailable")?;
        references.push(display(viewport)?);
    }
    assert!(
        references
            .iter()
            .skip(1)
            .any(|frame| *frame != references[0])
    );
    for (phase, expected) in references.into_iter().enumerate() {
        viewport
            .draw_temporal(scene.frame(&draws), &scene.motion, phase != 0, None)?
            .context("temporal blend frame was unavailable")?;
        assert!(
            display(viewport)? == expected,
            "glass escaped its occluder in phase {phase}"
        );
    }
    println!(
        "glass with a shared subpixel outline stayed behind jittered depth for all eight phases"
    );
    Ok(())
}

fn draw(
    first_vertex: u32,
    vertex_count: u32,
    alpha: AlphaMode,
    texture: Option<DrawTexture>,
) -> Draw {
    Draw {
        first_vertex,
        vertex_count,
        texture,
        alpha,
    }
}

fn material_quad(scene: &mut Geometry, rect: [f32; 4], depth: f32, color: [f32; 4], u: f32) {
    let first = scene.vertices.len();
    scene.quad(rect, depth, color, [0.0; 2]);
    for vertex in &mut scene.vertices[first..] {
        vertex.uv = [u, 0.5];
        vertex.normal_roughness = [0.0, 0.0, 1.0, 1.5];
        vertex.view_metallic = [0.0, 0.0, 1.0, if rect[0] == 46.0 { 1.0 } else { 0.0 }];
    }
}

fn near(left: [u8; 4], right: [u8; 4]) {
    assert!(
        left.into_iter().zip(right).all(|(a, b)| a.abs_diff(b) <= 1),
        "{left:?} versus {right:?}"
    );
}

fn upload(viewport: &mut WgpuViewport, pixels: &[[u8; 4]]) -> Result<TextureHandle> {
    viewport.upload_texture(TextureUpload {
        extent: Extent {
            width: pixels.len() as u32,
            height: 1,
        },
        format: TextureFormat::Rgba8Unorm,
        mips: &[pixels.as_flattened().to_vec()],
    })
}
