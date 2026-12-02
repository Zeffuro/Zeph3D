use anyhow::Result;
use zeph_rhi::{
    AlphaMode, AntiAliasing, Draw, DrawTexture, Extent, Frame, MaterialDetailVertex,
    MaterialUvVertex, Options, TextureFormat, TextureHandle, TextureUpload, Vertex,
};

use crate::{WgpuOffscreen, WgpuViewport, gpu_errors};

const SIZE: Extent = Extent {
    width: 16,
    height: 8,
};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_material_alpha_preserves_cutout_depth_and_blends_in_submission_order() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for mode in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = WgpuOffscreen::new_with_options(
            SIZE,
            Options {
                validation: true,
                anti_aliasing: mode,
                ..Default::default()
            },
        )?;
        println!(
            "{} effective {}",
            target.adapter_name(),
            target.anti_aliasing().as_str()
        );
        let white = target.upload_texture(texture(&[vec![255; 4]], TextureFormat::Rgba8Unorm))?;
        let mask = target.upload_texture(texture(
            &[vec![255, 255, 255, 128, 255, 255, 255, 255]],
            TextureFormat::Rgba8Srgb,
        ))?;
        let translucent = target.upload_texture(texture(
            &[vec![255, 255, 255, 128]],
            TextureFormat::Rgba8Srgb,
        ))?;
        for detailed in [false, true] {
            check_alpha(&mut target, detailed, white, mask, translucent)?;
        }
        check_viewport(&target)?;
    }
    Ok(())
}

fn check_alpha(
    target: &mut WgpuOffscreen,
    detailed: bool,
    white: TextureHandle,
    mask: TextureHandle,
    translucent: TextureHandle,
) -> Result<()> {
    let material = |base_color| {
        Some(if detailed {
            DrawTexture::DetailedMaterial {
                base_color,
                metallic_roughness: white,
                normal: white,
                occlusion: white,
                emissive: white,
                samplers: Default::default(),
                separate_uvs: false,
            }
        } else {
            DrawTexture::Material {
                base_color,
                metallic_roughness: white,
                samplers: Default::default(),
                separate_uvs: false,
            }
        })
    };
    let mask_vertices = quad(0.6, [1.0, 1.0, 1.0, 0.6], true);
    let background = quad(0.3, [0.0, 0.0, 1.0, 1.0], false);
    let green = quad(0.5, [0.05, 0.9, 0.08, 0.5], true);
    let red = quad(0.5, [0.85, 0.04, 0.03, 0.75], true);
    let vertices = [mask_vertices, background, green, red].concat();
    let details = [MaterialDetailVertex {
        alpha_cutoff: 0.5,
        ..Default::default()
    }; 24];
    let draws = [
        draw(0, AlphaMode::Mask, material(mask)),
        draw(6, AlphaMode::Opaque, None),
        draw(18, AlphaMode::Blend, material(translucent)),
        draw(12, AlphaMode::Blend, material(translucent)),
    ];
    let baseline = target.draw_rgba8(frame(&vertices[..12], &details[..12], &draws[..2]))?;
    let background = pixel(&baseline, 3);
    assert_eq!(background, [0, 0, 255, 255]);
    let barrier = pixel(&baseline, 12);
    assert_ne!(barrier, background);
    assert_eq!(barrier[3], 255);

    let plain_details = if detailed { &details[..6] } else { &[] };
    let reference = |target: &mut WgpuOffscreen, vertices: &[Vertex]| {
        target.draw_rgba8(frame(
            vertices,
            plain_details,
            &[draw(0, AlphaMode::Opaque, material(translucent))],
        ))
    };
    let red_ref = pixel(&reference(target, &red)?, 3);
    let green_ref = pixel(&reference(target, &green)?, 3);
    let actual = target.draw_rgba8(frame(&vertices, &details, &draws))?;
    assert_eq!(pixel(&actual, 12), barrier);
    let actual = pixel(&actual, 3);
    assert_eq!(actual[3], 255);
    let red_alpha = 0.75 * 128.0 / 255.0;
    let green_alpha = 0.5 * 128.0 / 255.0;
    for i in 0..3 {
        let red = decode(red_ref[i]) * red_alpha + decode(background[i]) * (1.0 - red_alpha);
        let combined = decode(green_ref[i]) * green_alpha + red * (1.0 - green_alpha);
        assert!(
            actual[i].abs_diff(encode(combined)) <= 2,
            "{actual:?} at channel {i}"
        );
    }
    println!("detailed {detailed}: mask kept {barrier:?}, blended through cutout {actual:?}");
    Ok(())
}

fn check_viewport(target: &WgpuOffscreen) -> Result<()> {
    let render = &target.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        SIZE,
        target.anti_aliasing(),
    )?;
    let white = viewport.upload_texture(texture(&[vec![255; 4]], TextureFormat::Rgba8Unorm))?;
    let vertices = [
        quad(0.3, [0.2, 0.3, 0.9, 0.8], true),
        quad(0.5, [1.0, 0.3, 0.2, 0.5], true),
    ]
    .concat();
    let details = [MaterialDetailVertex {
        alpha_cutoff: 0.5,
        ..Default::default()
    }; 12];
    let material = DrawTexture::Material {
        base_color: white,
        metallic_roughness: white,
        samplers: Default::default(),
        separate_uvs: false,
    };
    let draws = [
        draw(0, AlphaMode::Mask, Some(material)),
        draw(6, AlphaMode::Blend, Some(material)),
    ];
    let frame = frame(&vertices, &details, &draws);
    let submit = |viewport: &mut WgpuViewport, sample_id| -> Result<()> {
        let report = gpu_errors(&render.device, "validating blended viewport", || {
            viewport.draw_with_diagnostics(frame, sample_id)
        })??;
        assert_eq!(report.passes, ["Draw"]);
        assert_eq!(report.draw_calls, 2);
        assert_eq!(report.masked_draw_calls, 1);
        assert_eq!(report.blended_draw_calls, 1);
        Ok(())
    };
    submit(&mut viewport, 0)?;
    let resized = Extent {
        width: 23,
        height: 13,
    };
    assert!(viewport.resize(resized)?);
    assert_eq!(viewport.extent(), resized);
    submit(&mut viewport, 1)?;
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_material_uvs_sample_independent_maps_across_alpha_modes() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for mode in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = WgpuOffscreen::new_with_options(
            SIZE,
            Options {
                validation: true,
                anti_aliasing: mode,
                ..Default::default()
            },
        )?;
        println!(
            "{} effective {}",
            target.adapter_name(),
            target.anti_aliasing().as_str()
        );
        assert_eq!(target.anti_aliasing(), mode);
        check_material_uvs(&mut target)?;
    }
    Ok(())
}

fn check_material_uvs(target: &mut WgpuOffscreen) -> Result<()> {
    let texels = [
        [[200, 130, 110, 164], [100, 180, 90, 215]],
        [[255, 24, 235, 255], [255, 200, 35, 255]],
        [[128, 128, 255, 255], [237, 128, 196, 255]],
        [[255, 255, 255, 255], [40, 255, 255, 255]],
        [[22, 40, 60, 255], [88, 15, 32, 255]],
    ];
    let mut upload = |texel_range: std::ops::Range<usize>| -> Result<[TextureHandle; 5]> {
        let [base, metallic, normal, occlusion, emissive] = texels.map(|pixels| {
            target.upload_texture(texture(
                &[pixels[texel_range.clone()].concat()],
                TextureFormat::Rgba8Unorm,
            ))
        });
        Ok([base?, metallic?, normal?, occlusion?, emissive?])
    };
    let maps = upload(0..2)?;
    let selected_texels = [upload(0..1)?, upload(1..2)?];
    let variants = [
        (false, AlphaMode::Opaque, true),
        (true, AlphaMode::Opaque, false),
        (false, AlphaMode::Mask, true),
        (true, AlphaMode::Opaque, true),
        (true, AlphaMode::Mask, true),
        (false, AlphaMode::Blend, true),
        (true, AlphaMode::Blend, true),
    ];
    let details = vec![
        MaterialDetailVertex {
            tangent: [1.0, 0.0, 0.0, 1.0],
            emissive_occlusion: [0.2, 0.2, 0.2, 1.0],
            normal_scale: 1.0,
            alpha_cutoff: 0.5,
        };
        6 * variants.len()
    ];
    let capture = |target: &mut WgpuOffscreen, use_uvs, changed_map: Option<usize>| {
        let mut vertices = Vec::new();
        let mut draws = Vec::new();
        let mut material_uvs = Vec::new();
        for (index, (detailed, alpha, uses_uvs)) in variants.into_iter().enumerate() {
            let mut selected = [0, 1, 0, 1, 1].map(|texel| texel ^ (index % 2));
            if let Some(role) = changed_map {
                selected[role] ^= 1;
            }
            let separate_uvs = use_uvs && uses_uvs;
            let [base_color, metallic_roughness, normal, occlusion, emissive] =
                if uses_uvs && !use_uvs {
                    std::array::from_fn(|map| selected_texels[selected[map]][map])
                } else {
                    maps
                };
            let material = if detailed {
                DrawTexture::DetailedMaterial {
                    base_color,
                    metallic_roughness,
                    normal,
                    occlusion,
                    emissive,
                    samplers: Default::default(),
                    separate_uvs,
                }
            } else {
                DrawTexture::Material {
                    base_color,
                    metallic_roughness,
                    samplers: Default::default(),
                    separate_uvs,
                }
            };
            let uv = |role: usize| [0.25 + 0.5 * selected[role] as f32, 0.5];
            draws.push(draw(vertices.len() as u32, alpha, Some(material)));
            vertices.extend(quad(0.5, [0.8, 0.75, 0.7, 0.9], true).map(|mut vertex| {
                vertex.clip_position[0] = (vertex.clip_position[0] + 2.0 * index as f32 + 1.0)
                    / variants.len() as f32
                    - 1.0;
                vertex.uv = uv(0);
                vertex.view_metallic[3] = 0.9;
                vertex
            }));
            material_uvs.extend(
                [MaterialUvVertex {
                    metallic_roughness: uv(1),
                    normal: uv(2),
                    occlusion: uv(3),
                    emissive: uv(4),
                }; 6],
            );
        }
        let frame = Frame {
            material_uvs: if use_uvs { &material_uvs } else { &[] },
            ..frame(&vertices, &details, &draws)
        };
        if use_uvs && changed_map.is_none() {
            let error = target
                .draw_rgba8(Frame {
                    material_uvs: &material_uvs[1..],
                    ..frame
                })
                .unwrap_err();
            assert!(
                error.to_string().contains("material UV vertices"),
                "{error}"
            );
        }
        target.draw_rgba8(frame)
    };
    let expected = capture(target, false, None)?;
    assert_eq!(capture(target, true, None)?, expected);
    for (role, label) in ["base color", "metallic", "normal", "occlusion", "emissive"]
        .into_iter()
        .enumerate()
    {
        let changed = capture(target, false, Some(role))?;
        assert_ne!(changed, expected, "{label}");
        assert_eq!(capture(target, true, Some(role))?, changed, "{label}");
    }
    Ok(())
}

fn texture(mips: &[Vec<u8>], format: TextureFormat) -> TextureUpload<'_> {
    TextureUpload {
        extent: Extent {
            width: mips[0].len() as u32 / 4,
            height: 1,
        },
        format,
        mips,
    }
}

fn quad(depth: f32, color: [f32; 4], shaded: bool) -> [Vertex; 6] {
    [
        [-1.0, -1.0],
        [1.0, -1.0],
        [-1.0, 1.0],
        [-1.0, 1.0],
        [1.0, -1.0],
        [1.0, 1.0],
    ]
    .map(|[x, y]| Vertex {
        clip_position: [x, y, depth, 1.0],
        color,
        uv: [(x + 1.0) * 0.5, (1.0 - y) * 0.5],
        normal_roughness: [0.0, 0.0, 1.0, if shaded { 1.6 } else { 0.0 }],
        view_metallic: [0.0, 0.0, 1.0, 0.0],
    })
}

fn draw(first_vertex: u32, alpha: AlphaMode, texture: Option<DrawTexture>) -> Draw {
    Draw {
        first_vertex,
        vertex_count: 6,
        alpha,
        texture,
    }
}

fn frame<'a>(
    vertices: &'a [Vertex],
    details: &'a [MaterialDetailVertex],
    draws: &'a [Draw],
) -> Frame<'a> {
    Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices,
        material_details: details,
        material_uvs: &[],
        draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    }
}

fn pixel(bytes: &[u8], x: usize) -> [u8; 4] {
    bytes.as_chunks::<4>().0[3 * SIZE.width as usize + x]
}

fn decode(value: u8) -> f32 {
    let v = f32::from(value) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn encode(value: f32) -> u8 {
    let v = if value <= 0.0031308 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}
