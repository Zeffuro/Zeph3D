use zeph_rhi::{IndexedTransparency, ResidentVisibilityInstances, temporal_passes};

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_indexed_glass_preserves_depth_and_history() -> Result<()> {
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
        let images = verify_modes(&mut viewport, compute)?;
        if compute {
            indirect = Some(images);
        } else {
            assert_eq!(indirect.as_ref(), Some(&images));
        }
    }
    println!(
        "{}: indexed glass modes kept masks and depth, with glass excluded from history",
        adapter.get_info().name
    );
    Ok(())
}

fn verify_modes(viewport: &mut WgpuViewport, compute: bool) -> Result<[Vec<u8>; 2]> {
    let upload = |viewport: &mut WgpuViewport, pixels: &[[u8; 4]]| {
        viewport.upload_texture(TextureUpload {
            format: TextureFormat::Rgba8Unorm,
            extent: Extent {
                width: pixels.len() as u32,
                height: 1,
            },
            mips: &[pixels.as_flattened().to_vec()],
        })
    };
    let white = upload(viewport, &[[255; 4]])?;
    let detail = upload(viewport, &[[128, 128, 255, 255]])?;
    let mask = upload(viewport, &[[255, 255, 255, 0], [255; 4]])?;
    let transparent = upload(viewport, &[[255, 255, 255, 0]])?;
    let ranges = [
        ([-0.8, 0.8], 0.60, [1.0, 0.0, 0.0, 0.50], AlphaMode::Blend),
        ([-0.8, 0.8], 0.40, [0.0, 1.0, 0.0, 0.50], AlphaMode::Blend),
        ([-0.8, -0.4], 0.80, BLUE, AlphaMode::Opaque),
        ([0.35, 0.8], 0.85, BLUE, AlphaMode::Mask),
    ];
    let vertices = ranges
        .iter()
        .flat_map(|&([left, right], depth, color, _)| {
            QUAD.map(|[x, y]| VisibilityMaterialVertex {
                position: [left + (right - left) * (x + 1.0) * 0.5, 0.75 * y, depth],
                color,
                uv: [(x + 1.0) * 0.5, 0.5],
                normal_roughness: [0.0, 0.0, 1.0, 1.5],
                surface: [0.0, 0.0, 0.5, 2.0],
                emissive_occlusion: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            })
        })
        .collect::<Vec<_>>();
    let mesh = |count: usize| {
        VisibilityMesh::new_textured(
            vertices[..count * 4].to_vec(),
            (0..count as u16)
                .flat_map(|range| INDICES.map(|i| i + range * 4))
                .collect(),
        )
    };
    let mixed = mesh(4)?;
    let blend_only = mesh(2)?;
    let draws = std::array::from_fn::<_, 4, _>(|i| {
        let alpha = ranges[i].3;
        Draw {
            first_vertex: (i * 6) as u32,
            vertex_count: 6,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: if alpha == AlphaMode::Mask {
                    mask
                } else {
                    white
                },
                metallic_roughness: detail,
                normal: detail,
                occlusion: white,
                emissive: white,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
            alpha,
        }
    });
    let residents = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.0, 1.0],
        color: [1.0, 1.0, 1.0, 0.8],
    }])?;
    let origin = VisibilityView::new(IDENTITY)?;
    let mut outside = IDENTITY;
    outside[3][0] = 4.0;
    let outside = VisibilityView::new(outside)?;
    let frame = |mesh, view, draws, mode| {
        indexed(
            VisibilityFrame::with_mesh(view, mesh, &residents).with_transparency(mode),
            draws,
        )
    };
    let mut hidden_glass = draws;
    for draw in &mut hidden_glass[..2] {
        let Some(DrawTexture::DetailedMaterial { base_color, .. }) = &mut draw.texture else {
            unreachable!("expected indexed material");
        };
        *base_color = transparent;
    }
    let mut settled = [Vec::new(), Vec::new()];
    for (mode, image) in [IndexedTransparency::Sorted, IndexedTransparency::Weighted]
        .into_iter()
        .zip(&mut settled)
    {
        let composed = frame(&mixed, origin, &draws, mode);
        let without_glass = frame(&mixed, origin, &hidden_glass, mode);
        let mut edges = Vec::new();
        for sample in 1..=TEMPORAL_SAMPLES {
            submit(viewport, without_glass, sample > 1)?;
            edges.push(left_edge(&display(viewport)?));
        }
        viewport.draw(composed)?;
        let expected = display(viewport)?;
        let first = submit(viewport, composed, true)?;
        assert_eq!(first.samples, 1);
        let report = first.diagnostics.unwrap();
        assert_eq!(report.indexed_transparency, Some(mode));
        assert_eq!(report.passes, temporal_passes(Some(mode), compute));
        assert_eq!(report.gpu_visibility, compute);
        assert_eq!(report.masked_draw_calls, 1);
        assert_eq!(report.blended_draw_calls, 2);
        let weighted = mode == IndexedTransparency::Weighted;
        assert_eq!(
            report.weighted_attachment_bytes,
            u64::from(EXTENT.width * EXTENT.height * 14) * u64::from(weighted)
        );
        assert!(
            expected
                .iter()
                .zip(display(viewport)?)
                .all(|(&a, b)| a.abs_diff(b) <= 2)
        );
        assert_eq!(left_edge(&display(viewport)?), edges[0]);
        for samples in 2..=TEMPORAL_SAMPLES {
            assert_eq!(submit(viewport, composed, true)?.samples, samples);
            assert_eq!(left_edge(&display(viewport)?), edges[samples as usize - 1]);
        }
        *image = display(viewport)?;
        let state = viewport.temporal.as_ref().unwrap();
        let history = readback(viewport, &state.history[state.write ^ 1].color, 8)?;
        let offset = ((32 * EXTENT.width + 32) * 8) as usize;
        assert_eq!(&history[offset..offset + 8], &[0, 0, 0, 0, 0, 0, 0, 0x48]);
        for x in [9, 53] {
            let [red, green, blue, alpha] = pixel(image, EXTENT, [x, 32]);
            assert!(
                blue > red && blue > green && alpha == 255,
                "opaque or masked depth at {x}"
            );
        }
        for x in [32, 46] {
            let [red, green, blue, alpha] = pixel(image, EXTENT, [x, 32]);
            assert!(
                red > blue && green > blue && alpha == 255,
                "glass or mask hole at {x}"
            );
        }
        let hidden = submit(viewport, frame(&mixed, outside, &draws, mode), true)?
            .diagnostics
            .unwrap();
        assert_eq!(hidden.passes, temporal_passes(None, compute));
        assert_eq!(hidden.blended_draw_calls, 0);
        assert_eq!(hidden.weighted_attachment_bytes, 0);
        assert!(
            hidden
                .graph
                .unwrap()
                .resources()
                .all(|resource| resource.name() != "indexed translucent instances")
        );
        let transparent = submit(
            viewport,
            frame(&blend_only, origin, &draws[..2], mode),
            true,
        )?;
        assert_eq!(transparent.samples, 1);
        let report = transparent.diagnostics.unwrap();
        assert_eq!(report.passes, temporal_passes(Some(mode), false));
        assert!(!report.gpu_visibility && report.blended_draw_calls == 2);
        assert_blend_input(report.graph.unwrap(), mode, true);
        assert!(pixel(&display(viewport)?, EXTENT, [32, 32])[0] > 0);
        let cached = submit(
            viewport,
            frame(&blend_only, origin, &draws[..2], mode),
            true,
        )?;
        assert_blend_input(cached.diagnostics.unwrap().graph.unwrap(), mode, false);
    }
    viewport.render.disable_weighted_transparency();
    let report = submit(
        viewport,
        frame(&mixed, origin, &draws, IndexedTransparency::Weighted),
        false,
    )?
    .diagnostics
    .unwrap();
    assert_eq!(
        report.indexed_transparency,
        Some(IndexedTransparency::Sorted)
    );
    assert_eq!(report.weighted_attachment_bytes, 0);
    assert_eq!(
        report.passes,
        temporal_passes(Some(IndexedTransparency::Sorted), compute)
    );
    Ok(settled)
}

fn assert_blend_input(graph: &CompiledGraph, mode: IndexedTransparency, uploaded: bool) {
    let blend = match mode {
        IndexedTransparency::Sorted => {
            let pass = graph.passes().last().unwrap();
            assert_eq!(pass.name(), "Temporal transparency");
            pass
        }
        IndexedTransparency::Weighted => {
            let [.., accumulate, resolve] = graph.passes() else {
                panic!("expected accumulation followed by resolve");
            };
            assert_eq!(accumulate.name(), "weighted transparency accumulation");
            assert_eq!(resolve.name(), "weighted transparency resolve");
            assert!(
                accumulate
                    .reads()
                    .iter()
                    .any(|&(_, usage)| usage == zeph_rhi::Usage::DepthTest)
            );
            assert_eq!(resolve.reads().len(), 3);
            assert!(
                resolve
                    .reads()
                    .iter()
                    .all(|&(_, usage)| usage == zeph_rhi::Usage::Sampled)
            );
            accumulate
        }
    };
    let &input = blend
        .reads()
        .iter()
        .find(|&&(id, _)| graph.resource(id).unwrap().name() == "indexed translucent instances")
        .unwrap();
    assert_eq!(input.1, zeph_rhi::Usage::Vertex);
    assert_eq!(
        graph.passes()[0]
            .writes()
            .contains(&(input.0, zeph_rhi::Usage::Upload)),
        uploaded
    );
    assert!(
        graph
            .passes()
            .iter()
            .filter(|pass| pass.id() != blend.id())
            .all(|pass| !pass.reads().contains(&input))
    );
}

fn left_edge(image: &[u8]) -> Vec<u8> {
    // Both glass layers share the blue occluder's fractional-pixel left edge.
    image
        .as_chunks::<{ EXTENT.width as usize * 4 }>()
        .0
        .iter()
        .flat_map(|row| row[..8 * 4].iter().copied())
        .collect()
}
