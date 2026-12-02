use zeph_rhi::{
    DrawTexture, TEMPORAL_CULL_PASSES, TEMPORAL_PASSES, TextureFormat, TextureSampler,
    TextureUpload, VisibilityFrame, VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh,
    VisibilityView,
};

use super::*;
use crate::viewport::TemporalSubmission;

mod blend;
mod lod;
mod mixed;
mod mixed_lod;
mod motion;
mod translation;

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];
const QUAD: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
const INDICES: [u16; 6] = [0, 1, 2, 0, 2, 3];
const BLACK: [u8; 4] = [0, 0, 0, 255];

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_indexed_preserves_indirect_instances_and_masked_depth() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let mut indirect = None;
    for compute in [true, false] {
        let default_limits = wgpu::Limits::default();
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits {
                    max_storage_buffers_per_shader_stage: if compute {
                        default_limits.max_storage_buffers_per_shader_stage
                    } else {
                        2
                    },
                    ..default_limits
                },
                ..Default::default()
            }))?;
        let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
        let images = [
            verify_reprojection(&mut viewport, compute)?,
            verify_textured_ranges(&mut viewport, compute)?,
        ];
        if compute {
            indirect = Some(images);
        } else {
            assert_eq!(indirect.as_ref(), Some(&images));
        }
    }
    println!(
        "{}: indexed GPU and CPU paths produced the same motion and masked output",
        adapter.get_info().name
    );
    Ok(())
}

fn verify_reprojection(viewport: &mut WgpuViewport, compute: bool) -> Result<Vec<u8>> {
    let quad = VisibilityMesh::new(
        QUAD.map(|[x, y]| [x, y, 0.0, 1.0]).to_vec(),
        INDICES.to_vec(),
    )?;
    let candidates = [
        VisibilityInstance {
            center_half_size: [-1.23, 0.0, 0.5, 0.17],
            color: [0.0, 1.0, 0.0, 1.0],
        },
        VisibilityInstance {
            center_half_size: [0.0, 0.0, 0.2, 0.92],
            color: BLUE,
        },
        VisibilityInstance {
            center_half_size: [0.0, 0.0, 0.75, 0.2],
            color: RED,
        },
    ];
    let instances = zeph_rhi::ResidentVisibilityInstances::new(candidates.to_vec())?;
    let view = VisibilityView::new(IDENTITY)?;
    assert!(!view.contains(&candidates[0]));
    let prior = indexed(VisibilityFrame::with_mesh(view, &quad, &instances), &[]);
    let report = submit(viewport, prior, true)?;
    assert_eq!(report.samples, 1);
    let diagnostics = report.diagnostics.unwrap();
    assert_eq!(diagnostics.gpu_visibility, compute);
    assert_eq!(diagnostics.visibility_candidates, Some(3));
    assert_eq!(diagnostics.gpu_visibility_sampled, compute);
    assert_visibility_inputs(diagnostics.graph.unwrap(), compute, true);
    if compute {
        crate::viewport::tests::poll_until(std::time::Duration::from_secs(5), || {
            let Some(sample) = viewport.poll_gpu_diagnostics()? else {
                return Ok(false);
            };
            assert_eq!(sample.id, 1);
            assert_eq!(sample.visible_instances, Some(2));
            assert_eq!(sample.elapsed_ns, None);
            Ok(true)
        })?;
    } else {
        assert!(viewport.poll_gpu_diagnostics()?.is_none());
    }
    assert_eq!(
        diagnostics.passes,
        if compute {
            TEMPORAL_CULL_PASSES
        } else {
            TEMPORAL_PASSES
        }
    );
    for samples in 2..=TEMPORAL_SAMPLES {
        let report = submit(viewport, prior, true)?;
        assert_eq!(report.samples, samples);
        assert_visibility_inputs(report.diagnostics.unwrap().graph.unwrap(), compute, false);
    }
    assert_eq!(
        pixel(&display(viewport)?, EXTENT, [32, 32]),
        [255, 0, 0, 255]
    );

    let mut shear = IDENTITY;
    shear[2][0] = 0.75;
    let moved = VisibilityView::new(shear)?;
    assert!(moved.contains(&candidates[0]));
    let frame = indexed(VisibilityFrame::with_mesh(moved, &quad, &instances), &[]);
    let report = submit(viewport, frame, true)?;
    assert_eq!(report.samples, TEMPORAL_SAMPLES);
    assert_visibility_inputs(
        report.diagnostics.unwrap().graph.unwrap(),
        compute,
        !compute,
    );
    let image = display(viewport)?;
    assert_eq!(pixel(&image, EXTENT, [4, 32]), [0, 255, 0, 255]);
    assert_eq!(pixel(&image, EXTENT, [32, 32]), [0, 0, 255, 255]);
    assert_eq!(pixel(&image, EXTENT, [50, 32]), [255, 0, 0, 255]);
    let state = viewport.temporal.as_ref().unwrap();
    let history = readback(viewport, &state.history[state.write ^ 1].color, 8)?;
    for (x, expected) in [(4, 0x3c00), (32, 0x3c00), (50, 0x4800)] {
        let offset = ((32 * EXTENT.width + x) * 8 + 6) as usize;
        assert_eq!(
            u16::from_le_bytes(history[offset..offset + 2].try_into().unwrap()),
            expected
        );
    }

    let replacement = zeph_rhi::ResidentVisibilityInstances::new(candidates.to_vec())?;
    let new_batch = indexed(VisibilityFrame::with_mesh(moved, &quad, &replacement), &[]);
    assert_eq!(submit(viewport, new_batch, true)?.samples, 1);
    assert_eq!(submit(viewport, new_batch, true)?.samples, 2);
    assert_eq!(submit(viewport, new_batch, false)?.samples, 1);
    let cubes = indexed(VisibilityFrame::new(view, &candidates[1..]), &[]);
    assert_eq!(submit(viewport, cubes, true)?.samples, 1);
    assert_eq!(submit(viewport, cubes, true)?.samples, 2);
    assert_eq!(
        submit(
            viewport,
            indexed(VisibilityFrame::new(view, &candidates[2..]), &[]),
            true
        )?
        .samples,
        1
    );
    Ok(image)
}

fn assert_visibility_inputs(graph: &CompiledGraph, compute: bool, uploaded: bool) {
    use zeph_rhi::Usage;
    let upload = &graph.passes()[0];
    let raster = graph
        .passes()
        .iter()
        .find(|pass| pass.name() == "Temporal raster")
        .unwrap();
    let (name, usage) = if compute {
        ("candidate instances", Usage::StorageRead)
    } else {
        ("compacted camera instances", Usage::Vertex)
    };
    let &(instances, _) = raster
        .reads()
        .iter()
        .find(|&&(id, _)| graph.resource(id).unwrap().name() == name)
        .unwrap();
    assert!(raster.reads().contains(&(instances, usage)));
    assert_eq!(
        upload.writes().contains(&(instances, Usage::Upload)),
        uploaded
    );
    if let Some(cull) = graph
        .passes()
        .iter()
        .find(|pass| pass.name() == "frustum cull")
    {
        assert!(compute);
        assert!(cull.reads().contains(&(instances, Usage::StorageRead)));
        assert!(
            cull.writes()
                .iter()
                .any(|&(id, _)| raster.reads().contains(&(id, Usage::Indirect)))
        );
    } else {
        assert!(!compute);
    }
}

fn verify_textured_ranges(viewport: &mut WgpuViewport, compute: bool) -> Result<Vec<u8>> {
    let mask = viewport.upload_texture(TextureUpload {
        format: TextureFormat::Rgba8Srgb,
        extent: Extent {
            width: 2,
            height: 1,
        },
        mips: &[vec![255, 255, 255, 0, 255, 255, 255, 255]],
    })?;
    let packed = viewport.upload_texture(TextureUpload {
        format: TextureFormat::Rgba8Unorm,
        extent: Extent {
            width: 1,
            height: 1,
        },
        mips: &[vec![255, 255, 0, 255]],
    })?;
    let normal = viewport.upload_texture(TextureUpload {
        format: TextureFormat::Rgba8Unorm,
        extent: Extent {
            width: 1,
            height: 1,
        },
        mips: &[vec![128, 128, 255, 255]],
    })?;
    let mesh = VisibilityMesh::new_textured(
        [0.75, 0.25]
            .into_iter()
            .flat_map(|depth| {
                QUAD.map(|[x, y]| VisibilityMaterialVertex {
                    position: [x * 0.8, y * 0.8, depth],
                    color: if depth > 0.5 { RED } else { BLUE },
                    uv: [(x + 1.0) * 0.5, 0.5],
                    normal_roughness: [0.0, 0.0, 1.0, 1.5],
                    surface: [0.0, 1.0, 0.5, 2.0],
                    emissive_occlusion: [0.0, 0.0, 0.0, 1.0],
                    ..Default::default()
                })
            })
            .collect(),
        [INDICES, INDICES.map(|i| i + 4)].concat(),
    )?;
    let instances = zeph_rhi::ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 4],
    }])?;
    let batch = VisibilityFrame::with_mesh(VisibilityView::new(IDENTITY)?, &mesh, &instances);
    let texture = Some(DrawTexture::DetailedMaterial {
        base_color: mask,
        metallic_roughness: packed,
        normal,
        occlusion: packed,
        emissive: mask,
        samplers: [TextureSampler::default(); 5],
        separate_uvs: true,
    });
    let draws = [
        Draw {
            first_vertex: 0,
            vertex_count: 6,
            texture,
            alpha: AlphaMode::Mask,
        },
        Draw {
            first_vertex: 6,
            vertex_count: 6,
            texture,
            alpha: AlphaMode::Opaque,
        },
    ];
    let frame = indexed(batch, &draws);
    viewport.draw(frame)?;
    let ordinary = display(viewport)?;
    let report = submit(viewport, frame, true)?;
    let diagnostics = report.diagnostics.unwrap();
    assert_eq!(report.samples, 1);
    assert_eq!(diagnostics.gpu_visibility, compute);
    assert_eq!(diagnostics.textured_draw_calls, 2);
    assert_eq!(diagnostics.masked_draw_calls, 1);
    let seed = display(viewport)?;
    assert!(
        ordinary
            .iter()
            .zip(&seed)
            .all(|(&a, &b)| a.abs_diff(b) <= 1)
    );
    for samples in 2..=TEMPORAL_SAMPLES {
        assert_eq!(submit(viewport, frame, true)?.samples, samples);
    }
    let settled = display(viewport)?;
    assert_eq!(pixel(&settled, EXTENT, [0, 0]), BLACK);
    let [red, _, blue, alpha] = pixel(&settled, EXTENT, [16, 32]);
    assert!(
        blue > red && alpha == 255,
        "mask must reveal blue opaque layer"
    );
    let [red, _, blue, alpha] = pixel(&settled, EXTENT, [48, 32]);
    assert!(
        red > blue && alpha == 255,
        "mask must occlude blue with the red layer"
    );
    Ok(settled)
}

fn indexed<'a>(batch: VisibilityFrame<'a>, draws: &'a [Draw]) -> Frame<'a> {
    Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(batch),
    }
}

fn submit(
    viewport: &mut WgpuViewport,
    frame: Frame<'_>,
    continuous: bool,
) -> Result<TemporalSubmission> {
    viewport
        .draw_temporal(frame, &[], continuous, Some(1))?
        .context("indexed temporal viewport was unavailable")
}
