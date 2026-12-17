use bytemuck::Zeroable;
use zeph_rhi::{
    AlphaMode, AoUniform, Draw, DrawTexture, LightingFrame, LightingUniforms, MaterialDetailVertex,
    MaterialUvVertex, TextureFilter, TextureFormat, TextureHandle, TextureSampler, TextureUpload,
    Vertex, VisibilityMaterialVertex,
};

use super::*;
use crate::WgpuViewport;

const SIZE: Extent = Extent {
    width: 96,
    height: 48,
};
const RESIZED: Extent = Extent {
    width: 100,
    height: 52,
};
const TRIANGLES: [u16; 6] = [0, 1, 2, 0, 2, 3];
const IDENTITY: [[f32; 4]; 4] = [
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 1., 0.],
    [0., 0., 0., 1.],
];

#[test]
#[ignore = "requires a native wgpu GPU with four samples and indirect drawing"]
fn native_alpha_coverage_writes_sample_depth_and_keeps_binary_fallbacks() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let quads = [
        quad(0.7, [-0.75, 0.75]),
        quad(0.3, [-0.75, 0.75]),
        quad(0.9, [0.4, 0.75]),
    ];
    let mesh = VisibilityMesh::new_textured(
        quads
            .into_iter()
            .flatten()
            .map(|[x, y, z, u]| VisibilityMaterialVertex {
                position: [x, y, z],
                color: [1.; 4],
                uv: [u, 0.5],
                normal_roughness: [0., 0., 1., 1.5],
                surface: [0., 0., 0.5, 0.],
                emissive_occlusion: [0.7, 0.7, 0.7, 0.],
                ..Default::default()
            })
            .collect(),
        (0..3)
            .flat_map(|quad| TRIANGLES.map(|i| 4 * quad + i))
            .collect(),
    )?;
    let instances = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0., 0., 0., 1.],
        color: [1.; 4],
    }])?;
    let view = VisibilityView::with_eye(IDENTITY, [0., 0., 1., 1.])?;
    let indexed = indexed_frame(view, &mesh, &instances);
    let details = [MaterialDetailVertex {
        alpha_cutoff: 0.5,
        emissive_occlusion: [0.7, 0.7, 0.7, 0.],
        ..Default::default()
    }; 18];
    let uvs = [MaterialUvVertex::default(); 18];
    let vertices = |hdr| {
        quads
            .into_iter()
            .enumerate()
            .flat_map(|(layer, quad)| {
                TRIANGLES.map(|i| {
                    let [x, y, z, u] = quad[i as usize];
                    Vertex {
                        clip_position: [x, y, z, 1.],
                        color: [1.; 4],
                        uv: [u, 0.5],
                        normal_roughness: [0., 0., 1., 1.5],
                        view_metallic: if hdr {
                            [0., f32::from(u8::from(layer == 0)), 0., 0.]
                        } else {
                            [0., 0., 1., 0.]
                        },
                    }
                })
            })
            .collect::<Vec<_>>()
    };
    for aa in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let (mut gpu, mut cpu) = indexed_targets(SIZE, aa)?;
        let gpu_textures = upload(|texture| gpu.upload_texture(texture))?;
        let cpu_textures = upload(|texture| cpu.upload_texture(texture))?;
        for (hdr, ao) in [(false, false), (true, false), (true, true)] {
            let lighting = hdr.then(|| lighting(ao));
            let frame = Frame {
                lighting,
                ..indexed
            };
            let gpu_draws = draws(&gpu_textures, hdr, true, true);
            let cpu_draws = draws(&cpu_textures, hdr, true, true);
            assert!(gpu.render.uses_visibility_compute(Frame {
                draws: &gpu_draws,
                ..frame
            }));
            assert!(!cpu.render.uses_visibility_compute(Frame {
                draws: &cpu_draws,
                ..frame
            }));
            let indirect = capture(&mut gpu, frame, gpu_draws)?;
            let direct = capture(&mut cpu, frame, cpu_draws)?;
            assert_eq!(indirect, direct, "indexed HDR {hdr}, AO {ao}");
            let compact = ao
                && aa == AntiAliasing::Msaa4x
                && std::env::var_os("ZEPH_AO_INPUT").is_some_and(|s| s == "depth");
            assert_eq!(gpu.render.compact_msaa_ao(), compact);
            assert_eq!(cpu.render.compact_msaa_ao(), compact);

            let vertices = vertices(hdr);
            for (detailed, separate_uvs) in
                [(false, false), (false, true), (true, false), (true, true)]
            {
                if hdr && !(detailed && separate_uvs) {
                    continue;
                }
                let streamed = Frame {
                    vertices: &vertices,
                    material_details: &details,
                    material_uvs: if separate_uvs { &uvs } else { &[] },
                    lighting,
                    visibility: None,
                    ..indexed
                };
                capture(
                    &mut gpu,
                    streamed,
                    draws(&gpu_textures, hdr, detailed, separate_uvs),
                )?;
                assert!(!gpu.render.compact_msaa_ao());
            }
            if compact {
                assert_eq!(capture(&mut gpu, frame, gpu_draws)?, indirect);
                assert!(gpu.render.compact_msaa_ao());
            }
            println!(
                "{} {}, HDR {hdr}, AO {ao}: indexed midpoint {:?}; CPU and GPU matched",
                gpu.adapter_name(),
                aa.as_str(),
                pixel(&indirect, 48, 24),
            );
        }
        verify_viewport(&gpu, indexed)?;
        verify_viewport(&cpu, indexed)?;
    }
    Ok(())
}

fn capture(
    target: &mut WgpuOffscreen,
    frame: Frame<'_>,
    masked_draws: [Draw; 3],
) -> Result<Vec<u8>> {
    let draw_frame = |draws| Frame { draws, ..frame };
    let mut opaque_draws = masked_draws;
    opaque_draws[0].alpha = AlphaMode::Opaque;
    let opaque = if frame.visibility.is_some() && frame.lighting.is_none() {
        Some(target.draw_rgba8(draw_frame(&opaque_draws))?)
    } else {
        None
    };
    let mut draws = masked_draws;
    draws[0].alpha = AlphaMode::Coverage;
    let covered = target.draw_rgba8(draw_frame(&draws))?;
    let masked = target.draw_rgba8(draw_frame(&masked_draws))?;
    assert_eq!(target.draw_rgba8(draw_frame(&draws))?, covered);
    if let Some(opaque) = opaque {
        assert_ne!(pixel(&opaque, 23, 24), pixel(&masked, 23, 24));
        assert_eq!(target.draw_rgba8(draw_frame(&opaque_draws))?, opaque);
    }
    if target.anti_aliasing() == AntiAliasing::Off {
        assert_eq!(covered, masked, "AA Off fallback");
    } else {
        let hole = pixel(&masked, 23, 24);
        let solid = pixel(&masked, 73, 24);
        assert!(hole[2] > 170 && solid[0] > 170, "{hole:?}, {solid:?}");
        assert_eq!(pixel(&covered, 23, 24), hole);
        assert_eq!(pixel(&covered, 73, 24), solid);
        let opaque = pixel(&covered, 48, 9);
        assert_eq!(opaque, pixel(&masked, 48, 9));
        assert!(opaque[1] > 170 && opaque[0] < 60 && opaque[2] < 60);
        for (x, y) in [(48, 24), (49, 24), (48, 25), (49, 25)] {
            let midpoint = pixel(&covered, x, y);
            let front = pixel(&masked, x, y);
            assert!(
                [0.25, 0.5, 0.75].into_iter().any(|coverage| {
                    (0..3).all(|channel| {
                        let linear = decode(front[channel]) * coverage
                            + decode(hole[channel]) * (1.0 - coverage);
                        (decode(midpoint[channel]) - linear).abs() < 0.02
                    })
                }),
                "expected front and rear geometry in distinct samples at ({x}, {y}), got {midpoint:?}"
            );
            assert_eq!(midpoint[3], 255);
        }
    }
    if let Some(mut lighting) = frame.lighting {
        let check_ao = lighting.uses_ao() && target.anti_aliasing() == AntiAliasing::Msaa4x;
        lighting.uniforms.settings[2] = 1.0;
        let atlas = |draws| Frame {
            lighting: Some(lighting),
            ..draw_frame(draws)
        };
        let shadow = target.draw_rgba8(atlas(&draws))?;
        assert_eq!(
            target.draw_rgba8(atlas(&masked_draws))?,
            shadow,
            "binary shadow"
        );
        let values = [32, 48, 64].map(|x| pixel(&shadow, x, 24)[0]);
        assert!(
            values[0] < values[1] && values[1] == values[2],
            "{values:?}"
        );
        if check_ao {
            lighting.uniforms.settings[2] = 9.0;
            let ao = |draws| Frame {
                lighting: Some(lighting),
                ..draw_frame(draws)
            };
            let masked_ao = target.draw_rgba8(ao(&masked_draws))?;
            let covered_ao = target.draw_rgba8(ao(&draws))?;
            let mut occluded = false;
            for y in 18..30 {
                for x in 20..30 {
                    let reference = pixel(&masked_ao, x, y);
                    assert_eq!(pixel(&covered_ao, x, y), reference, "binary AO geometry");
                    occluded |= (1..255).contains(&reference[0]);
                }
            }
            assert!(
                occluded,
                "the coverage hole did not receive any ambient occlusion"
            );
        }
    }
    Ok(covered)
}

fn verify_viewport(target: &WgpuOffscreen, frame: Frame<'_>) -> Result<()> {
    let render = &target.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        SIZE,
        target.anti_aliasing(),
    )?;
    assert_eq!(viewport.anti_aliasing(), target.anti_aliasing());
    let mut draws = draws(
        &upload(|texture| viewport.upload_texture(texture))?,
        true,
        true,
        true,
    );
    draws[0].alpha = AlphaMode::Coverage;
    let frame = Frame {
        draws: &draws,
        lighting: Some(lighting(true)),
        ..frame
    };
    crate::gpu_errors(&render.device, "validating alpha coverage viewport", || {
        for (id, extent) in [SIZE, RESIZED].into_iter().enumerate() {
            assert_eq!(viewport.resize(extent)?, id == 1);
            let report = viewport.draw_with_diagnostics(frame, id as u64)?;
            assert_eq!(report.masked_draw_calls, 1);
            assert_eq!(
                report.alpha_coverage_draw_calls,
                usize::from(target.anti_aliasing() == AntiAliasing::Msaa4x),
            );
            assert_eq!(report.gpu_visibility, render.visibility_capacity() != 0);
            assert!(report.ao_active);
        }
        Ok::<(), anyhow::Error>(())
    })??;
    Ok(())
}

fn quad(z: f32, [bottom, top]: [f32; 2]) -> [[f32; 4]; 4] {
    [
        [-0.875, bottom, z, 0.],
        [0.875, bottom, z, 1.],
        [0.875, top, z, 1.],
        [-0.875, top, z, 0.],
    ]
}

fn lighting(ao: bool) -> LightingFrame<'static> {
    LightingFrame {
        environment: None,
        radiance_3d: None,
        material_decals: None,
        vertices: &[],
        uniforms: LightingUniforms {
            camera_matrix: IDENTITY,
            light_matrix: IDENTITY,
            eye: [0., 0., 1., 1.],
            sun: [0., 0., 1., 0.],
            settings: [0., 0., 3., 0.],
            ao: AoUniform {
                settings: if ao { [0.5, 1., 0., 0.] } else { [0.; 4] },
            },
            ..LightingUniforms::zeroed()
        },
    }
}

struct Textures {
    cutout: TextureHandle,
    hdr_cutout: TextureHandle,
    black: TextureHandle,
    white: TextureHandle,
    colors: [TextureHandle; 3],
}

fn upload(mut upload: impl FnMut(TextureUpload<'_>) -> Result<TextureHandle>) -> Result<Textures> {
    let mut texture = |pixels: &[u8]| {
        upload(TextureUpload {
            extent: Extent {
                width: pixels.len() as u32 / 4,
                height: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &[pixels.to_vec()],
        })
    };
    Ok(Textures {
        cutout: texture(&[255, 0, 0, 0, 255, 0, 0, 128, 255, 0, 0, 255])?,
        hdr_cutout: texture(&[0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 255])?,
        black: texture(&[0, 0, 0, 255])?,
        white: texture(&[255; 4])?,
        colors: [
            texture(&[255, 0, 0, 255])?,
            texture(&[0, 0, 255, 255])?,
            texture(&[0, 255, 0, 255])?,
        ],
    })
}

fn draws(textures: &Textures, hdr: bool, detailed: bool, separate_uvs: bool) -> [Draw; 3] {
    let sampler = TextureSampler {
        min_filter: TextureFilter::Nearest,
        mag_filter: TextureFilter::Nearest,
        ..Default::default()
    };
    std::array::from_fn(|layer| {
        let base_color = match (hdr, layer) {
            (true, 0) => textures.hdr_cutout,
            (false, 0) => textures.cutout,
            (true, _) => textures.black,
            (false, _) => textures.colors[layer],
        };
        Draw {
            first_vertex: layer as u32 * 6,
            vertex_count: 6,
            alpha: if layer == 0 {
                AlphaMode::Mask
            } else {
                AlphaMode::Opaque
            },
            texture: Some(if detailed {
                DrawTexture::DetailedMaterial {
                    base_color,
                    metallic_roughness: textures.white,
                    normal: textures.white,
                    occlusion: textures.white,
                    emissive: if hdr {
                        textures.colors[layer]
                    } else {
                        textures.black
                    },
                    samplers: [sampler; 5],
                    separate_uvs,
                }
            } else {
                DrawTexture::Material {
                    base_color,
                    metallic_roughness: textures.white,
                    samplers: [sampler; 2],
                    separate_uvs,
                }
            }),
        }
    })
}

fn pixel(bytes: &[u8], x: usize, y: usize) -> [u8; 4] {
    bytes.as_chunks::<4>().0[y * SIZE.width as usize + x]
}

fn decode(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}
