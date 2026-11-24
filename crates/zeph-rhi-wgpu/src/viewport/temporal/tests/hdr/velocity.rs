use zeph_rhi::{
    HdrMotion, MaterialDetailVertex, MaterialUvVertex, TextureFormat, TextureSampler, TextureUpload,
};

use super::debug::{self, REJECTED, RIGHT, STATIONARY, assert_palette};
use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_hdr_reuses_history_for_moving_flat_and_masked_objects() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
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
    let mask = upload(&mut viewport, &[[255, 255, 255, 0], [255; 4]])?;
    let data = upload(&mut viewport, &[[128, 128, 255, 255]])?;
    let white = upload(&mut viewport, &[[255; 4]])?;
    let mask_draw = Draw {
        first_vertex: 0,
        vertex_count: 6,
        texture: Some(DrawTexture::DetailedMaterial {
            base_color: mask,
            metallic_roughness: data,
            normal: data,
            occlusion: white,
            emissive: white,
            samplers: [TextureSampler::default(); 5],
            separate_uvs: true,
        }),
        alpha: AlphaMode::Mask,
    };

    for (name, draws) in [("flat", &[][..]), ("masked", &[mask_draw][..])] {
        let masked = !draws.is_empty();
        let old = Pose::new(0.0, masked);
        let moved = Pose::new(0.4375, masked);
        viewport.draw(old.frame(draws))?;
        for sample in 1..=TEMPORAL_SAMPLES {
            let report = submit_motion(
                &mut viewport,
                old.frame(draws),
                old.frame(draws),
                Some(sample > 1),
            )?;
            assert_eq!(report.samples, sample);
            let diagnostics = report.diagnostics.unwrap();
            assert!(diagnostics.passes.contains(&"HDR temporal velocity"));
            if sample == 1 {
                assert_velocity_uploads(diagnostics.graph.unwrap(), masked);
            }
        }
        let old_pixel = [35, 32];
        let new_pixel = [49, 32];
        let [red, _, blue, _] = pixel(&display(&viewport)?, EXTENT, old_pixel);
        assert!(red > blue, "{name} object must cover its old position");
        let moved_frame = moved.frame(draws);
        assert_eq!(
            submit_motion(&mut viewport, moved_frame, old.frame(draws), Some(true))?.samples,
            TEMPORAL_SAMPLES
        );
        let image = display(&viewport)?;
        let [red, _, blue, _] = pixel(&image, EXTENT, old_pixel);
        assert!(blue > red, "the disoccluded background must be visible");
        let [red, _, blue, _] = pixel(&image, EXTENT, new_pixel);
        assert!(red > blue, "the reprojected object must be visible");
        if masked {
            let [red, _, blue, _] = pixel(&image, EXTENT, [41, 32]);
            assert!(blue > red, "mask hole must retain its background");
        }
        let history = color_history(&viewport)?;
        assert_eq!(
            history_pixel(&history, old_pixel)[3],
            0x3c00,
            "{name} disocclusion"
        );
        assert_eq!(
            history_pixel(&history, new_pixel)[3],
            0x4800,
            "{name} velocity"
        );
        assert_eq!(
            submit_motion(&mut viewport, moved_frame, moved_frame, None)?.samples,
            TEMPORAL_SAMPLES
        );
        let history = color_history(&viewport)?;
        assert_eq!(
            history_pixel(&history, new_pixel)[3],
            0x3c00,
            "{name} unmatched object"
        );
        assert_eq!(
            history_pixel(&history, [10, 32])[3],
            0x4800,
            "{name} surviving background"
        );
        verify_debug(&mut viewport, old.frame(draws), moved_frame, masked)?;
        println!(
            "{name}: moving surface retained eight samples and motion debug separated velocity, disocclusion and prior coverage"
        );
    }
    Ok(())
}

fn assert_velocity_uploads(graph: &zeph_rhi::graph::CompiledGraph, masked: bool) {
    use zeph_rhi::graph::Usage;
    let upload = &graph.passes()[0];
    assert_eq!(upload.name(), "upload HDR frame inputs");
    let velocity = graph
        .passes()
        .iter()
        .find(|pass| pass.name() == "raster HDR motion vectors")
        .unwrap();
    for &(id, usage) in upload.writes() {
        assert_eq!(usage, Usage::Upload);
        let name = graph.resource(id).unwrap().name();
        let expected = match name {
            "HDR lighting uniforms" | "temporal settings" => Some(Usage::Uniform),
            "HDR flat vertices" | "HDR flat motion vertices" => Some(Usage::Vertex),
            "frame vertices" | "frame material details" | "HDR material motion vertices"
                if masked =>
            {
                Some(Usage::Vertex)
            }
            "frame material UVs" if masked => None,
            _ => panic!("unexpected HDR upload {name}"),
        };
        assert_eq!(
            velocity
                .reads()
                .iter()
                .find(|(resource, _)| *resource == id)
                .map(|(_, access)| *access),
            expected
        );
    }
    assert_eq!(upload.writes().len(), if masked { 8 } else { 4 });
}

fn verify_debug(
    viewport: &mut WgpuViewport,
    old: Frame<'_>,
    moved: Frame<'_>,
    masked: bool,
) -> Result<()> {
    let (flat, materials) = motion_vertices(old, old, true);
    let still = Some(HdrMotion {
        flat: &flat,
        materials: &materials,
    });
    let old_pixel = [35, 32];
    let new_pixel = [49, 32];
    assert_palette(
        &debug::render(viewport, old, still, true, false)?,
        old_pixel,
        REJECTED,
    );
    assert_palette(
        &debug::render(viewport, old, still, true, true)?,
        old_pixel,
        STATIONARY,
    );

    let (flat, materials) = motion_vertices(moved, old, true);
    let velocity = Some(HdrMotion {
        flat: &flat,
        materials: &materials,
    });
    let image = debug::render(viewport, moved, velocity, true, true)?;
    assert_palette(&image, old_pixel, REJECTED);
    assert_palette(&image, new_pixel, RIGHT);
    if masked {
        assert_palette(&image, [41, 32], STATIONARY);
    }

    let (flat, materials) = motion_vertices(moved, moved, false);
    let unmatched = Some(HdrMotion {
        flat: &flat,
        materials: &materials,
    });
    let image = debug::render(viewport, moved, unmatched, true, true)?;
    assert_palette(&image, new_pixel, REJECTED);
    assert_palette(&image, [10, 32], STATIONARY);
    assert_eq!(
        submit_motion(viewport, moved, moved, Some(true))?.samples,
        1
    );
    Ok(())
}

struct Pose {
    flat: Vec<LightingVertex>,
    material: Vec<Vertex>,
    details: Vec<MaterialDetailVertex>,
    uvs: Vec<MaterialUvVertex>,
}

impl Pose {
    fn new(dx: f32, masked: bool) -> Self {
        let mut flat = world_quad([-0.95, -0.95, 0.95, 0.95], 0.2, BLUE).to_vec();
        let bounds = [dx - 0.25, -0.25, dx + 0.25, 0.25];
        let mut material = Vec::new();
        if masked {
            material.extend(triangles(bounds).into_iter().map(|[x, y]| Vertex {
                clip_position: [x, y, 0.75, 1.0],
                color: RED,
                uv: [(x - bounds[0]) * 2.0, 0.5],
                normal_roughness: [0.0, 0.0, 1.0, 1.5],
                view_metallic: [2.0, AlphaMode::Mask.lighting_code(), 0.0, 0.0],
            }));
        } else {
            flat.extend(world_quad(bounds, 0.75, RED));
        }
        let details = vec![
            MaterialDetailVertex {
                emissive_occlusion: [1.0, 0.0, 0.0, 1.0],
                alpha_cutoff: 0.5,
                ..Default::default()
            };
            material.len()
        ];
        let uvs = vec![MaterialUvVertex::default(); material.len()];
        Self {
            flat,
            material,
            details,
            uvs,
        }
    }

    fn frame<'a>(&'a self, draws: &'a [Draw]) -> Frame<'a> {
        Frame {
            draws,
            vertices: &self.material,
            material_details: &self.details,
            material_uvs: &self.uvs,
            ..world(&self.flat)
        }
    }
}

fn submit_motion(
    viewport: &mut WgpuViewport,
    frame: Frame<'_>,
    previous: Frame<'_>,
    pair_object: Option<bool>,
) -> Result<TemporalSubmission> {
    let (flat, materials) = motion_vertices(frame, previous, pair_object.is_some());
    viewport
        .draw_temporal_hdr_motion(
            frame,
            HdrMotion {
                flat: &flat,
                materials: &materials,
            },
            pair_object.unwrap_or(true),
            Some(1),
        )?
        .context("HDR temporal velocity was unavailable")
}

fn motion_vertices(
    frame: Frame<'_>,
    previous: Frame<'_>,
    paired: bool,
) -> (Vec<MotionVertex>, Vec<MotionVertex>) {
    let entry = |index: usize, current_clip, previous_clip| MotionVertex {
        current_clip,
        previous_clip,
        history_valid: u32::from(index < 6 || paired),
    };
    let flat_clip = |vertex: &LightingVertex| {
        let [x, y, z] = vertex.position;
        [x, y, z, 1.0]
    };
    let flat = frame
        .lighting
        .unwrap()
        .vertices
        .iter()
        .zip(previous.lighting.unwrap().vertices)
        .enumerate()
        .map(|(i, (current, old))| entry(i, flat_clip(current), flat_clip(old)))
        .collect::<Vec<_>>();
    let materials = frame
        .vertices
        .iter()
        .zip(previous.vertices)
        .enumerate()
        .map(|(i, (current, old))| entry(i + 6, current.clip_position, old.clip_position))
        .collect::<Vec<_>>();
    (flat, materials)
}
