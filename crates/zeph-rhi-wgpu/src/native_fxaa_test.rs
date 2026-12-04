use anyhow::Result;
use zeph_rhi::{
    AlphaMode, AntiAliasing, Draw, DrawTexture, Extent, Frame, LightingFrame, LightingUniforms,
    LightingVertex, Options, TextureFormat, TextureUpload, Vertex,
};

use crate::{WgpuOffscreen, WgpuViewport, attachments, gpu_errors};

const SIZE: Extent = Extent {
    width: 40,
    height: 40,
};
const EMPTY: Frame<'static> = Frame {
    clear: [0.0, 0.0, 0.0, 1.0],
    vertices: &[],
    material_details: &[],
    material_uvs: &[],
    draws: &[],
    lighting: None,
    project_surfaces: &[],
    terrain: None,
    radiance_2d: None,
    visibility: None,
};
const WORLD: [[f32; 2]; 3] = [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]];
const HUD: [[f32; 2]; 3] = [[-0.8, -0.75], [-0.3, -0.75], [-0.8, -0.25]];

#[test]
#[ignore = "requires a native wgpu GPU with timestamp queries"]
fn native_fxaa_filters_camera_edges_and_preserves_overlays() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut off = WgpuOffscreen::new(SIZE, true)?;
    let mut fxaa = WgpuOffscreen::new_with_options(
        SIZE,
        Options {
            validation: true,
            gpu_timing: true,
            anti_aliasing: AntiAliasing::Fxaa,
        },
    )?;
    assert_eq!(fxaa.anti_aliasing(), AntiAliasing::Fxaa);
    for format in [
        wgpu::TextureFormat::Bc1RgbaUnorm,
        wgpu::TextureFormat::Rgba32Float,
    ] {
        assert_eq!(
            attachments::negotiate(
                AntiAliasing::Fxaa,
                &fxaa.render.adapter,
                &fxaa.render.device,
                format,
            ),
            AntiAliasing::Off
        );
    }

    let mut vertices = Vec::from(triangle(WORLD, 0.5, [1.0, 0.25, 0.0, 1.0]));
    let world_draws = [draw(0, None)];
    let world = Frame {
        vertices: &vertices,
        draws: &world_draws,
        ..EMPTY
    };
    let sharp = off.draw_rgba8(world)?;
    let filtered = fxaa.draw_rgba8(world)?;
    let mut edge_count = 0;
    for (&[r0, ..], &[r, g, b, a]) in sharp
        .as_chunks::<4>()
        .0
        .iter()
        .zip(filtered.as_chunks::<4>().0)
    {
        assert!(matches!(r0, 0 | 255));
        assert_eq!([b, a], [0, 255]);
        if (20..235).contains(&r) {
            assert!((decode_srgb(g) / decode_srgb(r) - 0.25).abs() < 0.025);
            edge_count += 1;
        }
    }
    assert!(
        edge_count >= 30,
        "filtered camera edge pixels: {edge_count}"
    );
    assert_eq!(pixel(&filtered, 5, 28), pixel(&sharp, 5, 28));
    assert_eq!(pixel(&filtered, 32, 4), pixel(&sharp, 32, 4));
    assert!(fxaa.timed_frame(world)? > 0.0);
    let alpha_edge = Frame {
        clear: [0.0; 4],
        ..world
    };
    assert_eq!(fxaa.draw_rgba8(alpha_edge)?, off.draw_rgba8(alpha_edge)?);
    let flat = Frame {
        clear: [0.3, 0.1, 0.7, 0.5],
        ..EMPTY
    };
    assert_eq!(fxaa.draw_rgba8(flat)?, off.draw_rgba8(flat)?);

    vertices.extend(triangle(HUD, 0.2, [1.0, 0.0, 1.0, 1.0]));
    let occluded = Frame {
        vertices: &vertices,
        draws: &[
            draw(0, None),
            draw(3, Some(DrawTexture::ScreenOverlay(None))),
        ],
        ..EMPTY
    };
    assert_eq!(off.draw_rgba8(occluded)?, sharp);
    assert_eq!(fxaa.draw_rgba8(occluded)?, filtered);
    vertices.extend(triangle(HUD, 0.8, [0.0, 1.0, 0.0, 1.0]));
    let glyph = HUD.map(|[x, y]| [x, y - 0.23]);
    vertices.extend(triangle(glyph, 0.9, [1.0, 1.0, 1.0, 1.0]));
    let off_glyph = glyph_texture(&mut off)?;
    let fxaa_glyph = glyph_texture(&mut fxaa)?;
    let standard = |glyph| {
        [
            draw(0, None),
            draw(3, Some(DrawTexture::ScreenOverlay(None))),
            draw(6, Some(DrawTexture::ScreenOverlay(None))),
            draw(9, Some(DrawTexture::ScreenOverlay(Some(glyph)))),
        ]
    };
    let off_hud = off.draw_rgba8(Frame {
        vertices: &vertices,
        draws: &standard(off_glyph),
        ..EMPTY
    })?;
    let fxaa_hud = fxaa.draw_rgba8(Frame {
        vertices: &vertices,
        draws: &standard(fxaa_glyph),
        ..EMPTY
    })?;
    let mut solid_pixels = 0;
    let mut glyph_pixels = 0;
    for y in 23..SIZE.height {
        for x in 0..16 {
            let expected = pixel(&off_hud, x, y);
            assert_eq!(pixel(&fxaa_hud, x, y), expected);
            assert_ne!(expected, [255, 0, 255, 255]);
            solid_pixels += usize::from(expected == [0, 255, 0, 255]);
            glyph_pixels += usize::from(expected == [255; 4]);
        }
    }
    assert!(solid_pixels > 0 && glyph_pixels > 0);
    assert_eq!(
        fxaa.draw_rgba8(Frame {
            vertices: &vertices,
            draws: &standard(fxaa_glyph),
            ..EMPTY
        })?,
        fxaa_hud
    );

    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let lit = WORLD.map(|[x, y]| LightingVertex {
        position: [x, y, 0.5],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [1.0, 0.25, 0.0, 0.0],
        roughness: 0.5,
        emission: 4.0,
    });
    let lighting = LightingFrame {
        environment: None,
        radiance_3d: None,
        material_decals: None,
        vertices: &lit,
        uniforms: LightingUniforms {
            camera_matrix: identity,
            light_matrix: identity,
            eye: [0.0, 0.0, 1.0, 1.0],
            sun: [0.0, 0.0, 1.0, 0.0],
            ..bytemuck::Zeroable::zeroed()
        },
    };
    let hdr = Frame {
        lighting: Some(lighting),
        ..EMPTY
    };
    let hdr_sharp = off.draw_rgba8(hdr)?;
    let hdr_filtered = fxaa.draw_rgba8(hdr)?;
    assert_ne!(hdr_filtered, hdr_sharp);
    assert_eq!(pixel(&hdr_filtered, 5, 28), pixel(&hdr_sharp, 5, 28));
    let overlay = |glyph| [draw(0, None), draw(3, Some(DrawTexture::Sprite(glyph)))];
    let off_hud = off.draw_rgba8(Frame {
        vertices: &vertices[6..],
        draws: &overlay(off_glyph),
        ..hdr
    })?;
    let fxaa_hud = fxaa.draw_rgba8(Frame {
        vertices: &vertices[6..],
        draws: &overlay(fxaa_glyph),
        ..hdr
    })?;
    for y in 23..SIZE.height {
        for x in 0..16 {
            assert_eq!(pixel(&fxaa_hud, x, y), pixel(&off_hud, x, y));
        }
    }
    assert_ne!(off_hud, hdr_sharp);
    assert!(fxaa.timed_frame(hdr)? > 0.0);
    assert!(fxaa.last_lighting_timings().unwrap()[2] > 0.0);

    let coverage = triangle(HUD, 0.95, [1.0; 4]).map(|mut vertex| {
        vertex.uv = [0.375, 0.5];
        vertex
    });
    let overlay_lighting = hdr.lighting.map(|mut lighting| {
        lighting.vertices = &[];
        lighting
    });
    for (target, atlas) in [(&mut off, off_glyph), (&mut fxaa, fxaa_glyph)] {
        for lighting in [None, overlay_lighting] {
            let mut glyph = Draw {
                alpha: AlphaMode::Blend,
                ..draw(0, Some(DrawTexture::ScreenOverlay(Some(atlas))))
            };
            let nearest = target.draw_rgba8(Frame {
                vertices: &coverage,
                draws: &[glyph],
                lighting,
                ..EMPTY
            })?;
            glyph.texture = Some(DrawTexture::FilteredScreenOverlay(atlas));
            let linear = target.draw_rgba8(Frame {
                vertices: &coverage,
                draws: &[glyph],
                lighting,
                ..EMPTY
            })?;
            assert_eq!(pixel(&nearest, 6, 31), [255; 4]);
            let filtered = pixel(&linear, 6, 31);
            assert!(
                matches!(filtered, [180..=240, 180..=240, 180..=240, 255]),
                "{filtered:?} at {:?}, HDR {}",
                target.anti_aliasing(),
                lighting.is_some()
            );
            assert_eq!(pixel(&linear, 32, 4), pixel(&nearest, 32, 4));
        }
    }

    let render = &fxaa.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        SIZE,
        AntiAliasing::Fxaa,
    )?;
    gpu_errors(
        &render.device,
        "validating wgpu FXAA viewport resize",
        || {
            let report = viewport.draw_with_diagnostics(flat, 1)?;
            assert_eq!(report.passes, ["Draw", "FXAA", "Premultiply alpha"]);
            let graph = report.graph.unwrap();
            let straight = check_filter_source(graph, "draw");
            check_premultiply(graph, straight, "FXAA");
            let overlays = Frame {
                vertices: &vertices[..6],
                draws: &[
                    draw(0, None),
                    draw(3, Some(DrawTexture::ScreenOverlay(None))),
                ],
                ..EMPTY
            };
            let graph = viewport.draw_with_diagnostics(overlays, 2)?.graph.unwrap();
            assert_eq!(check_filter_source(graph, "draw"), graph.output());
            let overlay = graph.passes().last().unwrap();
            assert_eq!(overlay.name(), "screen overlays");
            assert!(
                overlay
                    .writes()
                    .iter()
                    .any(|&(_, usage)| usage == zeph_rhi::Usage::DepthAttachment)
            );
            let translucent = Frame {
                clear: [0.0, 0.0, 0.0, 0.5],
                ..overlays
            };
            let graph = viewport
                .draw_with_diagnostics(translucent, 6)?
                .graph
                .unwrap();
            let straight = check_filter_source(graph, "draw");
            check_premultiply(graph, straight, "screen overlays");
            assert!(viewport.resize(Extent {
                width: 57,
                height: 30
            })?);
            let bloom = Frame {
                lighting: hdr.lighting.map(|mut lighting| {
                    lighting.uniforms.bloom = [1.0, 0.25, 0.0, 0.0];
                    lighting
                }),
                ..hdr
            };
            let report = viewport.draw_with_diagnostics(bloom, 3)?;
            assert!(
                report
                    .passes
                    .ends_with(&["HDR bloom", "HDR resolve", "FXAA"])
            );
            let graph = report.graph.unwrap();
            assert_eq!(
                check_filter_source(graph, "resolve exposure and tone map"),
                graph.output()
            );
            let overlay = Frame {
                vertices: &vertices[6..9],
                draws: &[draw(0, Some(DrawTexture::ScreenOverlay(None)))],
                ..bloom
            };
            let graph = viewport.draw_with_diagnostics(overlay, 4)?.graph.unwrap();
            assert_eq!(
                check_filter_source(graph, "resolve exposure and tone map"),
                graph.output()
            );
            let filter = graph.passes().last().unwrap();
            assert!(
                filter
                    .reads()
                    .iter()
                    .any(|&(_, usage)| usage == zeph_rhi::Usage::Vertex)
            );
            assert_eq!(
                viewport.draw_with_diagnostics(flat, 5)?.passes,
                ["Draw", "FXAA", "Premultiply alpha"]
            );
            Ok::<(), anyhow::Error>(())
        },
    )??;

    println!(
        "{} FXAA softened {edge_count} LDR edge pixels and preserved {solid_pixels} solid and {glyph_pixels} glyph pixels",
        fxaa.adapter_name()
    );
    Ok(())
}

fn check_filter_source(
    graph: &zeph_rhi::graph::CompiledGraph,
    producer: &str,
) -> zeph_rhi::graph::ResourceId {
    use zeph_rhi::{Transition, Usage};
    let passes = graph.passes();
    let index = passes
        .iter()
        .position(|pass| pass.name() == "FXAA")
        .unwrap();
    let filter = &passes[index];
    let source = filter
        .reads()
        .iter()
        .find(|&(_, usage)| *usage == Usage::Sampled)
        .unwrap()
        .0;
    assert_eq!(passes[index - 1].name(), producer);
    assert!(
        passes[index - 1]
            .writes()
            .contains(&(source, Usage::ColorAttachment))
    );
    assert!(filter.transitions().contains(&Transition {
        resource: source,
        before: Some(Usage::ColorAttachment),
        after: Usage::Sampled,
    }));
    let &[(output, Usage::ColorAttachment)] = filter.writes() else {
        panic!("expected one FXAA color attachment");
    };
    output
}

fn check_premultiply(
    graph: &zeph_rhi::graph::CompiledGraph,
    straight: zeph_rhi::graph::ResourceId,
    producer: &str,
) {
    use zeph_rhi::{Transition, Usage};
    let [.., scene, premultiply] = graph.passes() else {
        panic!("expected scene color and premultiplication passes");
    };
    assert_eq!(scene.name(), producer);
    assert!(scene.writes().contains(&(straight, Usage::ColorAttachment)));
    assert_eq!(premultiply.name(), "premultiply viewport alpha");
    assert_eq!(premultiply.reads(), &[(straight, Usage::Sampled)]);
    assert_eq!(
        premultiply.writes(),
        &[(graph.output(), Usage::ColorAttachment)]
    );
    assert!(premultiply.transitions().contains(&Transition {
        resource: straight,
        before: Some(Usage::ColorAttachment),
        after: Usage::Sampled,
    }));
}

fn triangle(points: [[f32; 2]; 3], z: f32, color: [f32; 4]) -> [Vertex; 3] {
    points.map(|[x, y]| Vertex {
        clip_position: [x, y, z, 1.0],
        color,
        uv: [0.25 * f32::signum(x + 0.6) + 0.5, 0.5],
        ..Default::default()
    })
}

fn draw(first_vertex: u32, texture: Option<DrawTexture>) -> Draw {
    Draw {
        first_vertex,
        texture,
        vertex_count: 3,
        alpha: AlphaMode::Opaque,
    }
}

fn glyph_texture(target: &mut WgpuOffscreen) -> Result<zeph_rhi::TextureHandle> {
    target.upload_texture(TextureUpload {
        extent: Extent {
            width: 2,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &[vec![255, 255, 255, 255, 255, 255, 255, 0]],
    })
}

fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
    bytes.as_chunks::<4>().0[(y * SIZE.width + x) as usize]
}

fn decode_srgb(byte: u8) -> f64 {
    let value = f64::from(byte) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}
