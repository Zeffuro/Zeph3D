use anyhow::Result;
use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, LightingFrame, LightingUniforms, LightingVertex,
    MaterialDetailVertex, TextureSampler, Vertex,
};

use super::*;

mod ascii_overlay;
mod bloom;
mod coverage;
mod fxaa;
mod hdr_composition;
mod hdr_material;
mod indexed_basis;
mod indexed_blend;
mod indexed_hdr;
mod indexed_mixed;
mod indexed_upload;
mod indexed_visibility;
mod local_shadows;
mod material_alpha;
mod material_decals;
mod material_sampler;
mod material_uvs;
mod radiance_2d;
mod screen_edges;
mod shadow_cascades;
mod sprite_blend;
mod terrain;
mod texture_upload;

#[test]
fn extent_is_checked_before_device_creation() {
    for (extent, message) in [
        (
            Extent {
                width: 0,
                height: 1,
            },
            "must have nonzero area",
        ),
        (
            Extent {
                width: 1,
                height: VulkanOffscreen::MAX_DIMENSION + 1,
            },
            "exceeds the limit",
        ),
    ] {
        let Err(error) = VulkanOffscreen::new_with_options(extent, Options::default()) else {
            panic!("accepted invalid extent {extent:?}");
        };
        assert!(error.to_string().contains(message));
    }
}

#[test]
#[ignore = "requires a native Vulkan adapter with timestamps and the validation layer on Windows"]
fn native_offscreen_preserves_rows_depth_cutout_and_timing_after_reuse() -> Result<()> {
    let extent = Extent {
        width: 9,
        height: 5,
    };
    let mut target = VulkanOffscreen::new_with_options(
        extent,
        Options {
            gpu_timing: true,
            validation: cfg!(target_os = "windows"),
            ..Options::default()
        },
    )?;
    println!("Offscreen Vulkan on {}", target.adapter_name());
    let texture = target.upload_texture(TextureUpload {
        extent: Extent {
            width: 3,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &[vec![0, 0, 255, 255, 255, 0, 255, 0, 0, 255, 0, 255]],
    })?;
    let vertices = [
        quad([-1.0, -1.0 / 3.0], 0.7, [1.0, 0.0, 0.0, 1.0]),
        quad([-1.0, 1.0], 0.7, [1.0; 4]),
        quad([-1.0, 1.0], 0.7, [1.0, 1.0, 0.0, 1.0]),
        quad([-1.0, 1.0], 0.4, [0.0, 0.0, 1.0, 1.0]),
    ]
    .concat();
    let textures = [None, Some(DrawTexture::Sprite(texture)), None, None];
    let draws = std::array::from_fn::<_, 4, _>(|index| Draw {
        alpha: AlphaMode::Opaque,
        first_vertex: (index * 6) as u32,
        vertex_count: 6,
        texture: textures[index],
    });
    let frame = Frame {
        clear: [0.0, 0.0, 0.25, 0.5],
        vertices: &vertices,
        material_details: &[],
        material_uvs: &[],
        draws: &draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let pixels = target.draw_rgba8(frame)?;
    let pixel = |x, y| {
        let index = ((y * extent.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[index..index + 4]).unwrap()
    };
    assert_eq!(pixels.len(), (extent.width * extent.height * 4) as usize);
    let probes = [pixel(1, 0), pixel(4, 1), pixel(7, 0), pixel(4, 4)];
    println!("Mixed draw and clear probes {probes:?}");
    assert_eq!(
        probes[..3],
        [[255, 0, 0, 255], [255, 255, 0, 255], [0, 255, 0, 255]]
    );
    assert!(matches!(probes[3], [0, 0, 136..=138, 127..=128]));
    let elapsed = target.timed_frame(frame)?;
    assert!(elapsed.is_finite() && elapsed >= 0.0);
    assert_eq!(pixels, target.draw_rgba8(frame)?);
    target.unload_texture(texture)?;
    assert!(
        target
            .draw_rgba8(frame)
            .unwrap_err()
            .to_string()
            .contains("invalid Vulkan texture handle")
    );
    let clear = Frame {
        clear: [1.0, 0.0, 1.0, 1.0],
        vertices: &[],
        draws: &[],
        ..frame
    };
    assert!(
        target
            .draw_rgba8(clear)?
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 0, 255, 255])
    );
    Ok(())
}

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_msaa_resolves_cutout_depth_and_hdr_across_reused_frames() -> Result<()> {
    let extent = Extent {
        width: 16,
        height: 16,
    };
    let mut target = VulkanOffscreen::new_with_options(
        extent,
        Options {
            anti_aliasing: AntiAliasing::Msaa4x,
            validation: cfg!(target_os = "windows"),
            ..Options::default()
        },
    )?;
    println!(
        "{} ({})",
        target.adapter_name(),
        target.anti_aliasing().as_str()
    );
    assert_eq!(target.anti_aliasing(), AntiAliasing::Msaa4x);

    let texture = target.upload_texture(TextureUpload {
        extent: Extent {
            width: 2,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &[vec![255, 0, 0, 255, 255, 0, 0, 0]],
    })?;
    let near = quad([-1.0, -0.0625], 0.8, [1.0; 4]).map(|mut vertex| {
        vertex.uv = [vertex.uv[1], 0.0];
        vertex
    });
    let far = quad([-1.0, 1.0], 0.3, [0.0, 0.0, 1.0, 1.0]);
    let vertices = [near, far].concat();
    let basic = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &vertices,
        material_details: &[],
        material_uvs: &[],
        draws: &[
            Draw {
                alpha: AlphaMode::Opaque,
                first_vertex: 0,
                vertex_count: 6,
                texture: Some(DrawTexture::Sprite(texture)),
            },
            Draw {
                alpha: AlphaMode::Opaque,
                first_vertex: 6,
                vertex_count: 6,
                texture: None,
            },
        ],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let pixel = |pixels: &[u8], x, y| {
        let index = ((y * extent.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[index..index + 4]).unwrap()
    };
    let basic_pixels = target.draw_rgba8(basic)?;
    let edge = pixel(&basic_pixels, 7, 2);
    let [red, green, blue, alpha] = edge;
    println!("Cutout and depth edge {edge:?}");
    assert!((120..=200).contains(&red) && red.abs_diff(blue) <= 1);
    assert_eq!([green, alpha], [0, 255]);
    assert_eq!(pixel(&basic_pixels, 2, 2), [255, 0, 0, 255]);
    assert_eq!(pixel(&basic_pixels, 2, 6), [0, 0, 255, 255]);
    assert_eq!(pixel(&basic_pixels, 12, 2), [0, 0, 255, 255]);
    assert_eq!(target.draw_rgba8(basic)?, basic_pixels);

    let lit_vertices = near.map(|vertex| LightingVertex {
        position: vertex.clip_position[..3].try_into().unwrap(),
        normal: [1.0, 0.0, 0.0],
        albedo_metallic: [1.0, 1.0, 1.0, 0.0],
        roughness: 0.5,
        emission: 0.0,
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let hdr = Frame {
        vertices: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            radiance_3d: None,
            environment: None,
            material_decals: None,
            vertices: &lit_vertices,
            uniforms: LightingUniforms {
                camera_matrix: identity,
                light_matrix: identity,
                eye: [0.0, 0.0, 1.0, 1.0],
                sun: [0.0, 0.0, 1.0, 1.0],
                settings: [0.0, 0.0, 2.0, 0.0],
                local_light_count: [0; 4],
                local_lights: Default::default(),
                fog: Default::default(),
                bloom: [0.0; 4],
                grade: Default::default(),
                ao: Default::default(),
                view_depth: [0.0; 4],
                height_fog: Default::default(),
                shadow_cascades: Default::default(),
                local_shadows: Default::default(),
                sky_matrix: Default::default(),
                environment_irradiance: Default::default(),
                grade_ranges: Default::default(),
                screen_edges: Default::default(),
            },
        }),
        ..basic
    };
    let hdr_pixels = target.draw_rgba8(hdr)?;
    let edge = pixel(&hdr_pixels, 7, 4);
    println!("HDR linear shade edge {edge:?}");
    assert!(matches!(edge, [187..=189, 136..=138, 136..=138, 255]));
    assert!(matches!(
        pixel(&hdr_pixels, 2, 4),
        [255, 187..=189, 187..=189, 255]
    ));
    assert_eq!(pixel(&hdr_pixels, 12, 4), [0, 0, 0, 255]);
    assert_eq!(target.draw_rgba8(hdr)?, hdr_pixels);
    assert_eq!(target.draw_rgba8(basic)?, basic_pixels);

    let upload = |target: &mut VulkanOffscreen, words: [u16; 4]| {
        target.upload_texture(TextureUpload {
            extent: Extent {
                width: 1,
                height: 1,
            },
            format: TextureFormat::Rgba16Float,
            mips: &[words.into_iter().flat_map(u16::to_le_bytes).collect()],
        })
    };
    let red = upload(&mut target, [0x4400, 0, 0, 0x3c00])?;
    let blue = upload(&mut target, [0, 0, 0x4400, 0x3c00])?;
    let ordinary = hdr.lighting.unwrap();
    let imported = |handle| Frame {
        lighting: Some(LightingFrame {
            environment: Some(handle),
            uniforms: LightingUniforms {
                settings: [0.0, 2.0, 0.0, 0.0],
                ..ordinary.uniforms
            },
            ..ordinary
        }),
        ..hdr
    };
    let red_frame = target.draw_rgba8(imported(red))?;
    let blue_frame = target.draw_rgba8(imported(blue))?;
    assert!(matches!(pixel(&red_frame, 15, 15), [240..=255, 0, 0, 255]));
    assert!(matches!(pixel(&blue_frame, 15, 15), [0, 0, 240..=255, 255]));
    assert!(target.draw_rgba8(imported(texture)).is_err());
    target.unload_texture(blue)?;
    assert!(target.draw_rgba8(imported(blue)).is_err());
    assert_eq!(target.draw_rgba8(imported(red))?, red_frame);
    assert_eq!(target.draw_rgba8(hdr)?, hdr_pixels);

    let up = lit_vertices.map(|mut vertex| {
        vertex.normal = [0.0, 1.0, 0.0];
        vertex
    });
    let down = lit_vertices.map(|mut vertex| {
        vertex.normal = [0.0, -1.0, 0.0];
        vertex
    });
    let mut filtered = imported(red);
    let mut light = filtered.lighting.unwrap();
    light.uniforms.settings = [0.0, 3.0, 3.0, 0.0];
    light.uniforms.sun[3] = 0.0;
    light.uniforms.environment_irradiance[0] = [0.0, 0.5, 0.5, 0.0];
    light.uniforms.environment_irradiance[2] = [0.0, 0.4, -0.4, 0.0];
    light.vertices = &up;
    filtered.lighting = Some(light);
    let upward = pixel(&target.draw_rgba8(filtered)?, 2, 4);
    light.vertices = &down;
    filtered.lighting = Some(light);
    let downward = pixel(&target.draw_rgba8(filtered)?, 2, 4);
    assert!(upward[1] > upward[2] + 100, "{upward:?}");
    assert!(downward[2] > downward[1] + 100, "{downward:?}");
    light.uniforms.environment_irradiance[0][3] = -1.0;
    filtered.lighting = Some(light);
    let no_fill = target.draw_rgba8(filtered)?;
    assert_eq!(pixel(&no_fill, 2, 4), [0, 0, 0, 255]);
    assert_eq!(pixel(&no_fill, 15, 15), [255, 0, 0, 255]);
    Ok(())
}

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_material_samples_both_roles_and_rejects_stale_handles() -> Result<()> {
    let extent = Extent {
        width: 9,
        height: 5,
    };
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                validation: cfg!(target_os = "windows"),
                ..Options::default()
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let srgb = [128_u8, 64, 200];
        let packed = [5_u8, 201, 170, 255];
        let texel = Extent {
            width: 1,
            height: 1,
        };
        let base_color = target.upload_texture(TextureUpload {
            extent: texel,
            format: TextureFormat::Rgba8Srgb,
            mips: &[vec![srgb[0], srgb[1], srgb[2], 0]],
        })?;
        let metallic_roughness = target.upload_texture(TextureUpload {
            extent: texel,
            format: TextureFormat::Rgba8Unorm,
            mips: &[packed.to_vec()],
        })?;
        let vertices = quad([-1.0, 1.0], 0.7, [0.55, 0.55, 0.55, 1.0]).map(|mut vertex| {
            vertex.normal_roughness = [-0.19, 0.28, 0.94, 1.85];
            vertex.view_metallic = [0.0, 0.0, 1.0, 0.75];
            vertex
        });
        let reference_vertices = vertices.map(|mut vertex| {
            for (factor, encoded) in vertex.color[..3].iter_mut().zip(srgb) {
                *factor *= ((f32::from(encoded) / 255.0 + 0.055) / 1.055).powf(2.4);
            }
            vertex.normal_roughness[3] = 1.0 + 0.85 * f32::from(packed[1]) / 255.0;
            vertex.view_metallic[3] *= f32::from(packed[2]) / 255.0;
            vertex
        });
        let material = |base_color, metallic_roughness| Draw {
            alpha: AlphaMode::Opaque,
            first_vertex: 0,
            vertex_count: 6,
            texture: Some(DrawTexture::Material {
                base_color,
                metallic_roughness,
                samplers: [TextureSampler::default(); 2],
                separate_uvs: false,
            }),
        };
        let draws = [material(base_color, metallic_roughness)];
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: &[],
            material_uvs: &[],
            draws: &draws,
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        let reference = Frame {
            vertices: &reference_vertices,
            draws: &[Draw {
                texture: None,
                ..draws[0]
            }],
            ..frame
        };
        let actual = target.draw_rgba8(frame)?;
        let expected = target.draw_rgba8(reference)?;
        let probe = ((extent.width + 4) * 4) as usize;
        println!(
            "{} ({}) material {:?} and reference {:?}",
            target.adapter_name(),
            anti_aliasing.as_str(),
            &actual[probe..probe + 4],
            &expected[probe..probe + 4],
        );
        assert!(
            expected[probe..probe + 3]
                .iter()
                .all(|&channel| channel > 0)
        );
        assert!(
            actual
                .iter()
                .zip(&expected)
                .all(|(&a, &b)| a.abs_diff(b) <= 1)
        );
        assert_eq!(actual[probe + 3], 255);

        target.unload_texture(metallic_roughness)?;
        for stale in [draws[0], material(metallic_roughness, base_color)] {
            assert!(
                target
                    .draw_rgba8(Frame {
                        draws: &[stale],
                        ..frame
                    })
                    .unwrap_err()
                    .to_string()
                    .contains("invalid Vulkan texture handle")
            );
        }
        assert_eq!(target.draw_rgba8(reference)?, expected);
    }
    Ok(())
}

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_material_details_sample_maps_and_retire_stale_sets() -> Result<()> {
    let extent = Extent {
        width: 9,
        height: 5,
    };
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                validation: cfg!(target_os = "windows"),
                ..Options::default()
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let white = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [255; 4])?;
        let tilted = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [255, 128, 128, 255])?;
        let flat = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [128, 128, 255, 255])?;
        let occlusion = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [0, 255, 255, 255])?;
        let emissive = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 128, 0, 255])?;
        let plain = quad([-1.0, -0.5], 0.8, [1.0, 0.0, 0.0, 1.0]);
        let surface = quad([-1.0, 1.0], 0.7, [0.35, 0.35, 0.35, 1.0]).map(|mut vertex| {
            vertex.normal_roughness = [0.0, 0.0, 1.0, 1.65];
            vertex.view_metallic = [0.0, 0.0, 1.0, 0.0];
            vertex
        });
        let vertices = [plain, surface].concat();
        let filler = MaterialDetailVertex {
            alpha_cutoff: 0.0,
            tangent: [0.0; 4],
            emissive_occlusion: [0.0; 4],
            normal_scale: 0.0,
        };
        let detail = MaterialDetailVertex {
            alpha_cutoff: 0.0,
            tangent: [1.0, 0.0, 0.0, 1.0],
            emissive_occlusion: [1.0; 4],
            normal_scale: 1.0,
        };
        let details = [[filler; 6], [detail; 6]].concat();
        let draws = |normal, occlusion, emissive| {
            [
                Draw {
                    alpha: AlphaMode::Opaque,
                    first_vertex: 0,
                    vertex_count: 6,
                    texture: None,
                },
                Draw {
                    alpha: AlphaMode::Opaque,
                    first_vertex: 6,
                    vertex_count: 6,
                    texture: Some(DrawTexture::DetailedMaterial {
                        base_color: white,
                        metallic_roughness: white,
                        normal,
                        occlusion,
                        emissive,
                        samplers: [TextureSampler::default(); 5],
                        separate_uvs: false,
                    }),
                },
            ]
        };
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: &details,
            material_uvs: &[],
            draws: &draws(tilted, occlusion, emissive),
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        let probe =
            |pixels: &[u8], x: usize| <[u8; 4]>::try_from(&pixels[x * 4..x * 4 + 4]).unwrap();
        assert!(
            target
                .draw_rgba8(Frame {
                    material_details: &details[..6],
                    ..frame
                })
                .is_err()
        );
        let pixels = target.draw_rgba8(frame)?;
        assert_eq!(probe(&pixels, 1), [255, 0, 0, 255]);
        assert!(matches!(probe(&pixels, 4), [0, 127..=129, 0, 255]));
        assert_eq!(target.draw_rgba8(frame)?, pixels);
        assert_eq!(target.resources.commands.cached_detail_sets(), 1);
        let without_normal = target.draw_rgba8(Frame {
            draws: &draws(flat, occlusion, emissive),
            ..frame
        })?;
        let without_occlusion = target.draw_rgba8(Frame {
            draws: &draws(tilted, white, emissive),
            ..frame
        })?;
        assert!(probe(&without_normal, 4)[0] > probe(&without_occlusion, 4)[0]);
        assert!(probe(&without_occlusion, 4)[0] > 0);
        println!(
            "{} detail probe {:?}, flat {:?}, unoccluded {:?}",
            anti_aliasing.as_str(),
            probe(&pixels, 4),
            probe(&without_normal, 4),
            probe(&without_occlusion, 4)
        );
        assert_eq!(target.resources.commands.cached_detail_sets(), 3);

        target.unload_texture(occlusion)?;
        assert_eq!(target.resources.commands.cached_detail_sets(), 1);
        for stale in [
            draws(occlusion, white, emissive),
            draws(tilted, occlusion, emissive),
            draws(tilted, white, occlusion),
        ] {
            assert!(
                target
                    .draw_rgba8(Frame {
                        draws: &stale,
                        ..frame
                    })
                    .unwrap_err()
                    .to_string()
                    .contains("invalid Vulkan texture handle")
            );
        }
        let replacement = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [0, 255, 255, 255])?;
        assert_eq!(
            target.draw_rgba8(Frame {
                draws: &draws(tilted, replacement, emissive),
                ..frame
            })?,
            pixels
        );
        assert_eq!(target.resources.commands.cached_detail_sets(), 2);
    }
    Ok(())
}

#[test]
#[ignore = "requires native Vulkan and the validation layer on Windows"]
fn native_material_detail_cache_keeps_large_frames_and_retires_old_combinations() -> Result<()> {
    let mut target = VulkanOffscreen::new_with_options(
        Extent {
            width: 1,
            height: 1,
        },
        Options {
            validation: cfg!(target_os = "windows"),
            ..Options::default()
        },
    )?;
    let mut textures = Vec::new();
    for _ in 0..6 {
        textures.push(upload_texel(
            &mut target,
            TextureFormat::Rgba8Unorm,
            [255; 4],
        )?);
    }
    let white = textures[0];
    let draws: Vec<_> = (0..129)
        .map(|index| Draw {
            alpha: AlphaMode::Opaque,
            first_vertex: (index * 3) as u32,
            vertex_count: 3,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: white,
                metallic_roughness: white,
                normal: textures[index / 36],
                occlusion: textures[index / 6 % 6],
                emissive: textures[index % 6],
                samplers: [TextureSampler::default(); 5],
                separate_uvs: false,
            }),
        })
        .collect();
    let vertices = vec![Vertex::default(); 3 * draws.len()];
    let details = vec![
        MaterialDetailVertex {
            alpha_cutoff: 0.0,
            tangent: [0.0; 4],
            emissive_occlusion: [0.0; 4],
            normal_scale: 0.0,
        };
        vertices.len()
    ];
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &vertices,
        material_details: &details,
        material_uvs: &[],
        draws: &draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    target.draw_rgba8(frame)?;
    assert_eq!(target.resources.commands.cached_detail_sets(), 129);
    target.draw_rgba8(frame)?;
    assert_eq!(target.resources.commands.cached_detail_sets(), 129);
    target.draw_rgba8(Frame {
        vertices: &vertices[..3],
        material_details: &details[..3],
        draws: &draws[..1],
        ..frame
    })?;
    assert_eq!(target.resources.commands.cached_detail_sets(), 1);
    target.unload_texture(white)?;
    assert_eq!(target.resources.commands.cached_detail_sets(), 0);
    Ok(())
}

fn resize_output(target: &mut VulkanOffscreen, extent: vk::Extent2D) -> Result<()> {
    assert!(target.resources.ascii.is_none());
    target.resources.commands.wait()?;
    target.resources.color = Image::new(
        target.gpu.clone(),
        extent,
        OFFSCREEN_FORMAT,
        OFFSCREEN_USAGE,
        subresource(vk::ImageAspectFlags::COLOR),
    )?;
    target.resources.raster = RasterTargets::new(
        target.gpu.clone(),
        extent,
        OFFSCREEN_FORMAT,
        target.anti_aliasing,
    )?;
    target.resources.readback = None;
    target.extent = extent;
    target.scene_extent = extent;
    Ok(())
}

fn upload_texel(
    target: &mut VulkanOffscreen,
    format: TextureFormat,
    value: [u8; 4],
) -> Result<TextureHandle> {
    target.upload_texture(TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format,
        mips: &[value.to_vec()],
    })
}

fn quad(x: [f32; 2], depth: f32, color: [f32; 4]) -> [Vertex; 6] {
    let point = |side: usize, y, v| Vertex {
        clip_position: [x[side], y, depth, 1.0],
        color,
        uv: [side as f32, v],
        ..Default::default()
    };
    let top_left = point(0, 1.0, 0.0);
    let top_right = point(1, 1.0, 0.0);
    let bottom_right = point(1, 0.0, 1.0);
    let bottom_left = point(0, 0.0, 1.0);
    [
        top_left,
        bottom_left,
        bottom_right,
        top_left,
        bottom_right,
        top_right,
    ]
}
