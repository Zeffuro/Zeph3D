use glam::Mat4;
use zeph_rhi::{
    AntiAliasing, DrawTexture, HDR_TEMPORAL_COMPOSE_PASS, HDR_TEMPORAL_DEPTH_COPY_PASS,
    HDR_TEMPORAL_LAYERS_PASS, HDR_TEMPORAL_RESOLVE_PASS, HdrMotion, LightingFrame,
    LightingUniforms, LightingVertex, TextureFormat, TextureUpload, Usage,
};

use super::*;
use crate::{WgpuOffscreen, viewport::TemporalSubmission};

mod ao_depth;
mod debug;
mod indexed_motion;
mod material_decals;
mod mixed_flat;
mod velocity;

#[test]
#[ignore = "requires a native wgpu adapter with encoder timestamps"]
fn standalone_temporal_hdr_reports_total_and_active_lighting_passes() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut output = WgpuOffscreen::new_with_options(
        EXTENT,
        zeph_rhi::Options {
            anti_aliasing: AntiAliasing::Taa,
            gpu_timing: true,
            validation: true,
        },
    )?;
    let geometry = world_quad([-0.8, -0.8, 0.8, 0.8], 0.55, RED);
    let frame = world(&geometry);
    let (total, samples) = output.timed_frame_with_temporal(frame, None, true)?;
    let lighting = output
        .last_temporal_lighting()
        .context("missing HDR TAA lighting timings")?;
    assert_eq!(samples, Some(1));
    assert!(total.is_finite() && total > 0.0);
    assert_eq!(lighting.viewport_ns, Some(total));
    assert_eq!(
        lighting.lighting_pass_active,
        [false, true, true, false, false, false]
    );
    assert_eq!(lighting.lighting_pass_ns[0], 0.0);
    assert!(
        lighting.lighting_pass_ns[..3]
            .iter()
            .all(|ns| ns.is_finite() && *ns >= 0.0)
    );
    assert_eq!(lighting.lighting_pass_ns[3..], [0.0; 3]);
    assert_eq!(lighting.visibility_compute_ns, None);
    let (_, samples) = output.draw_with_temporal(frame, None, true, false)?;
    assert_eq!(samples, Some(2));
    assert!(output.last_temporal_lighting().is_none());

    let mut lit = frame;
    lit.lighting.as_mut().unwrap().uniforms.sun[3] = 1.;
    output.timed_frame_with_temporal(lit, None, true)?;
    let active = output
        .last_temporal_lighting()
        .context("missing sun timings")?;
    assert_eq!(
        active.lighting_pass_active,
        [true, true, true, false, false, false]
    );
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_hdr_preserves_linear_motion_and_composition() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
    verify_camera_reprojection(&mut viewport)?;
    verify_post_history_layers(&mut viewport, None)?;

    let sprite = viewport.upload_texture(TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        mips: &[vec![255; 4]],
        format: TextureFormat::Rgba8Srgb,
    })?;
    for front in [
        DrawTexture::WorldSprite(sprite),
        DrawTexture::WorldAtlasSprite(sprite),
    ] {
        verify_post_history_layers(
            &mut viewport,
            Some([front, DrawTexture::WorldSprite(sprite)]),
        )?;
    }

    let mut msaa = WgpuViewport::new_with_anti_aliasing(
        &adapter,
        &device,
        &queue,
        EXTENT,
        AntiAliasing::Msaa4x,
    )?;
    assert_eq!(msaa.anti_aliasing(), AntiAliasing::Msaa4x);
    let geometry = world_quad([-0.8, -0.8, 0.8, 0.8], 0.55, RED);
    let frame = world(&geometry);
    msaa.draw(frame)?;
    let reference = display(&msaa)?;
    assert_eq!(submit(&mut msaa, frame, true)?.samples, 1);
    assert_eq!(submit(&mut msaa, frame, true)?.samples, 2);
    let mut debug = frame;
    debug.lighting.as_mut().unwrap().uniforms.settings[2] = 9.0;
    assert!(msaa.draw_temporal(debug, &[], true, None)?.is_none());
    msaa.draw(frame)?;
    assert_eq!(reference, display(&msaa)?);
    assert_eq!(submit(&mut msaa, frame, true)?.samples, 1);
    println!(
        "{}: HDR reprojection, linear history, guides, particles, sprites, HUD and MSAA switch passed",
        adapter.get_info().name
    );
    Ok(())
}

fn verify_camera_reprojection(viewport: &mut WgpuViewport) -> Result<()> {
    let solid = [
        world_quad([-0.92, -0.92, 0.92, 0.92], 0.2, BLUE),
        world_quad([-0.20, -0.20, 0.20, 0.20], 0.75, RED),
    ]
    .concat();
    let frame = world(&solid);
    viewport.draw(frame)?;
    let reference = display(viewport)?;
    let report = submit(viewport, frame, true)?;
    assert_eq!(report.samples, 1);
    let passes = report.diagnostics.unwrap().passes;
    assert_eq!(
        passes,
        [
            "Directional shadow",
            "HDR shade",
            "HDR temporal reprojection",
            HDR_TEMPORAL_RESOLVE_PASS,
            HDR_TEMPORAL_COMPOSE_PASS,
            "HDR resolve",
        ]
    );
    assert_eq!(reference, display(viewport)?);
    for samples in 2..=TEMPORAL_SAMPLES {
        assert_eq!(submit(viewport, frame, true)?.samples, samples);
    }

    let mut moved = frame;
    moved.lighting.as_mut().unwrap().uniforms.camera_matrix[2][0] = 0.75;
    assert_eq!(submit(viewport, moved, true)?.samples, TEMPORAL_SAMPLES);
    let image = display(viewport)?;
    let old = [32, 32];
    let new = [50, 32];
    let [red, _, blue, _] = pixel(&image, EXTENT, old);
    assert!(blue > red);
    let [red, _, blue, _] = pixel(&image, EXTENT, new);
    assert!(red > blue);
    let history = color_history(viewport)?;
    let far = history_pixel(&history, old);
    let near = history_pixel(&history, new);
    assert_eq!(far[3], 0x3c00, "newly revealed far surface has one sample");
    assert_eq!(near[3], 0x4800, "near surface kept eight samples");
    assert!(
        far[2] > 0x3c00 && near[0] > 0x3c00,
        "scene-linear values exceeded one"
    );

    let mut changed = solid.clone();
    for vertex in &mut changed[6..] {
        vertex.position[0] += 0.20;
    }
    let changed = Frame {
        lighting: Some(LightingFrame {
            environment: None,
            vertices: &changed,
            ..moved.lighting.unwrap()
        }),
        ..frame
    };
    assert_eq!(submit(viewport, changed, true)?.samples, 1);
    assert_eq!(submit(viewport, changed, true)?.samples, 2);
    Ok(())
}

fn verify_post_history_layers(
    viewport: &mut WgpuViewport,
    sprites: Option<[DrawTexture; 2]>,
) -> Result<()> {
    let geometry = world_quad([-0.9, -0.9, 0.9, 0.9], 0.2, BLUE);
    let motion = geometry.map(|vertex| {
        let [x, y, z] = vertex.position;
        MotionVertex {
            current_clip: [x, y, z, 1.0],
            previous_clip: [x, y, z, 1.0],
            history_valid: 1,
        }
    });
    let sample = |viewport: &mut WgpuViewport, frame, continuous| {
        if sprites.is_some() {
            let report = viewport
                .draw_temporal_hdr_motion(
                    frame,
                    HdrMotion {
                        flat: &motion,
                        materials: &[],
                    },
                    continuous,
                    Some(1),
                )?
                .context("HDR temporal velocity was unavailable for sprites")?;
            assert!(
                report
                    .diagnostics
                    .as_ref()
                    .unwrap()
                    .passes
                    .contains(&"HDR temporal velocity")
            );
            Ok(report)
        } else {
            submit(viewport, frame, continuous)
        }
    };
    let center = [-0.5, -0.5, 0.5, 0.5];
    let guide = draw_quad(center, 0.6, [0.0, 0.5, 0.0, 1.0]);
    let particle = draw_quad(center, 0.4, [1.0, 0.0, 0.0, 0.8]);
    let ui = draw_quad([-0.2, 0.6, 0.2, 0.85], 0.5, [1.0, 0.0, 1.0, 1.0]);
    let vertices = [guide, particle, ui].concat();
    let draws = [
        Draw {
            first_vertex: 0,
            vertex_count: 6,
            texture: Some(sprites.map_or(DrawTexture::WorldGuide, |[front, _]| front)),
            alpha: AlphaMode::Opaque,
        },
        Draw {
            first_vertex: 6,
            vertex_count: 6,
            texture: sprites.map(|[_, rear]| rear),
            alpha: AlphaMode::Blend,
        },
        Draw {
            first_vertex: 12,
            vertex_count: 6,
            texture: None,
            alpha: AlphaMode::Opaque,
        },
    ];
    let guide_only = [draws[0], draws[2]];
    let particle_only = [
        Draw {
            first_vertex: 0,
            ..draws[1]
        },
        Draw {
            first_vertex: 6,
            ..draws[2]
        },
    ];
    let mut frame = Frame {
        vertices: &vertices,
        draws: &draws,
        ..world(&geometry)
    };
    frame.lighting.as_mut().unwrap().uniforms.bloom = [0.25, 0.6, 0.0, 0.0];
    let reference_vertices = [guide, ui].concat();
    let mut guide_only = guide_only;
    guide_only[1].first_vertex = 6;
    let reference = Frame {
        vertices: &reference_vertices,
        draws: &guide_only,
        ..frame
    };
    let particle_vertices = [particle, ui].concat();
    let particle = Frame {
        vertices: &particle_vertices,
        draws: &particle_only,
        ..frame
    };
    viewport.draw(reference)?;
    let expected = display(viewport)?;
    let opaque = Frame {
        vertices: &[],
        draws: &[],
        ..frame
    };
    sample(viewport, opaque, false)?;
    let opaque_center = history_pixel(&color_history(viewport)?, [32, 32]);
    viewport.draw(reference)?;
    let composed = sample(viewport, frame, true)?;
    assert_eq!(composed.samples, 1);
    let graph = composed.diagnostics.unwrap().graph.unwrap();
    let depth_copy = graph
        .passes()
        .iter()
        .find(|pass| pass.name() == HDR_TEMPORAL_DEPTH_COPY_PASS)
        .unwrap();
    let layers = graph
        .passes()
        .iter()
        .find(|pass| pass.name() == HDR_TEMPORAL_LAYERS_PASS)
        .unwrap();
    let [(opaque_depth, Usage::TransferSource)] = depth_copy.reads() else {
        panic!("expected opaque depth transfer");
    };
    let [(layer_depth, Usage::TransferDestination)] = depth_copy.writes() else {
        panic!("expected copy of opaque depth");
    };
    assert_ne!(opaque_depth, layer_depth);
    assert!(
        layers
            .writes()
            .contains(&(*layer_depth, Usage::DepthAttachment))
    );
    assert!(!layers.writes().iter().any(|(id, _)| id == opaque_depth));
    let phase_zero = display(viewport)?;
    assert_eq!(
        expected, phase_zero,
        "opaque composition depth should suppress the rear blend and preserve the HUD"
    );
    let first = history_pixel(&color_history(viewport)?, [32, 32]);
    assert_eq!(first, opaque_center);
    assert!(first[2] > 0x3c00);
    for samples in 2..=TEMPORAL_SAMPLES {
        assert_eq!(sample(viewport, frame, true)?.samples, samples);
    }
    let settled = display(viewport)?;
    assert_eq!(pixel(&settled, EXTENT, [32, 8]), [255, 0, 255, 255]);
    let history = color_history(viewport)?;
    assert_eq!(
        history_pixel(&history, [32, 32]),
        [first[0], first[1], first[2], 0x4800]
    );
    assert_eq!(sample(viewport, reference, true)?.samples, TEMPORAL_SAMPLES);
    assert_eq!(
        pixel(&display(viewport)?, EXTENT, [32, 32]),
        pixel(&settled, EXTENT, [32, 32])
    );
    let translucent = sample(viewport, particle, true)?;
    assert_eq!(translucent.samples, TEMPORAL_SAMPLES);
    let graph = translucent.diagnostics.unwrap().graph.unwrap();
    assert!(
        !graph
            .passes()
            .iter()
            .any(|pass| pass.name() == HDR_TEMPORAL_DEPTH_COPY_PASS)
    );
    let layers = graph
        .passes()
        .iter()
        .find(|pass| pass.name() == HDR_TEMPORAL_LAYERS_PASS)
        .unwrap();
    assert!(layers.reads().iter().any(|&(id, usage)| {
        usage == Usage::DepthTest
            && graph.resource(id).unwrap().name() == "current jittered HDR depth"
    }));
    assert!(
        layers
            .writes()
            .iter()
            .all(|(_, usage)| *usage == Usage::ColorAttachment)
    );
    let visible = display(viewport)?;
    assert!(pixel(&visible, EXTENT, [32, 32])[0] > pixel(&settled, EXTENT, [32, 32])[0]);
    assert_eq!(
        history_pixel(&color_history(viewport)?, [32, 32]),
        [first[0], first[1], first[2], 0x4800]
    );
    Ok(())
}

fn world_quad(bounds: [f32; 4], depth: f32, color: [f32; 4]) -> [LightingVertex; 6] {
    triangles(bounds).map(|[x, y]| LightingVertex {
        position: [x, y, depth],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [color[0], color[1], color[2], 0.0],
        roughness: 0.5,
        emission: 4.0,
    })
}

fn draw_quad(bounds: [f32; 4], depth: f32, color: [f32; 4]) -> [Vertex; 6] {
    triangles(bounds).map(|[x, y]| Vertex {
        clip_position: [x, y, depth, 1.0],
        color,
        uv: [0.5; 2],
        normal_roughness: [x, y, depth, 0.0],
        ..Vertex::default()
    })
}

fn triangles([x0, y0, x1, y1]: [f32; 4]) -> [[f32; 2]; 6] {
    [[x0, y0], [x1, y0], [x1, y1], [x0, y0], [x1, y1], [x0, y1]]
}

pub(super) fn world(vertices: &[LightingVertex]) -> Frame<'_> {
    Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices,
            uniforms: LightingUniforms {
                camera_matrix: Mat4::IDENTITY.to_cols_array_2d(),
                light_matrix: Mat4::IDENTITY.to_cols_array_2d(),
                eye: [0.0, 0.0, 1.0, 1.0],
                sun: [0.0, 0.0, 1.0, 0.0],
                view_depth: [0.0, 0.0, -1.0, 8.0],
                ..LightingUniforms::zeroed()
            },
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    }
}

fn submit(
    viewport: &mut WgpuViewport,
    frame: Frame<'_>,
    continuous: bool,
) -> Result<TemporalSubmission> {
    viewport
        .draw_temporal(frame, &[], continuous, Some(1))?
        .context("HDR temporal viewport was unavailable")
}

fn color_history(viewport: &WgpuViewport) -> Result<Vec<u8>> {
    let state = viewport.temporal.as_ref().unwrap();
    readback(viewport, &state.history[state.write ^ 1].color, 8)
}

fn history_pixel(data: &[u8], [x, y]: [u32; 2]) -> [u16; 4] {
    let offset = ((y * EXTENT.width + x) * 8) as usize;
    std::array::from_fn(|channel| {
        let start = offset + 2 * channel;
        u16::from_le_bytes(data[start..start + 2].try_into().unwrap())
    })
}
