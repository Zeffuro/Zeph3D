use zeph_rhi::{MaterialUvVertex, ShadowCascadeUniform, TextureAddressMode};

use super::*;

#[test]
#[ignore = "requires native Vulkan with timestamps, 4x MSAA and the validation layer on Windows"]
fn native_hdr_material_coverage_blending_and_cache_survive_reuse() -> Result<()> {
    let extent = Extent {
        width: 160,
        height: 80,
    };
    let legacy = quad([-0.95, 0.95], 0.25, [1.0; 4]).map(|vertex| LightingVertex {
        position: vertex.clip_position[..3].try_into().unwrap(),
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.0, 0.0, 0.0, 1.0],
        roughness: 0.5,
        emission: 0.0,
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let modes = [
        AlphaMode::Mask,
        AlphaMode::Opaque,
        AlphaMode::Blend,
        AlphaMode::Blend,
    ];
    let panels = [
        quad([-0.90, -0.50], 0.75, [1.0; 4]),
        quad([-0.40, -0.20], 0.75, [1.0; 4]),
        quad([0.20, 0.60], 0.80, [1.0, 1.0, 1.0, 0.5]),
        quad([0.20, 0.60], 0.70, [1.0, 1.0, 1.0, 0.5]),
    ];
    let mut vertices = panels
        .into_iter()
        .zip(modes)
        .flat_map(|(panel, mode)| {
            panel.map(|mut vertex| {
                vertex.normal_roughness = [0.0, 0.0, 1.0, 1.5];
                vertex.view_metallic = [1.0, mode.lighting_code(), 0.0, 0.0];
                vertex
            })
        })
        .collect::<Vec<_>>();
    for triangle in vertices[6..12].as_chunks_mut::<3>().0 {
        triangle.swap(1, 2);
    }
    let details = [MaterialDetailVertex {
        tangent: [1.0, 0.0, 0.0, 1.0],
        emissive_occlusion: [1.0; 4],
        normal_scale: 1.0,
        alpha_cutoff: 0.5,
    }; 24];
    let uvs = [MaterialUvVertex {
        emissive: [1.25, 0.5],
        ..Default::default()
    }; 24];
    let extent_2x1 = Extent {
        width: 2,
        height: 1,
    };
    let cutout_mips = [vec![255, 255, 255, 0, 255, 255, 255, 255]];
    let cutout = || TextureUpload {
        extent: extent_2x1,
        format: TextureFormat::Rgba8Srgb,
        mips: &cutout_mips,
    };

    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                gpu_timing: true,
                validation: cfg!(target_os = "windows"),
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let white = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [255; 4])?;
        let mask = target.upload_texture(cutout())?;
        let normal = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [128, 128, 255, 255])?;
        let black = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [0, 0, 0, 255])?;
        let red = target.upload_texture(TextureUpload {
            extent: extent_2x1,
            format: TextureFormat::Rgba8Srgb,
            mips: &[vec![255, 0, 0, 255, 0, 0, 0, 255]],
        })?;
        let green = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 255, 0, 255])?;
        let blue = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 0, 255, 255])?;
        let mut samplers = [TextureSampler::default(); 5];
        samplers[4].address_u = TextureAddressMode::Repeat;
        let draws = |mask| {
            std::array::from_fn::<_, 4, _>(|index| Draw {
                first_vertex: index as u32 * 6,
                vertex_count: 6,
                texture: Some(DrawTexture::DetailedMaterial {
                    base_color: [mask, mask, white, white][index],
                    metallic_roughness: white,
                    normal,
                    occlusion: black,
                    emissive: [red, red, green, blue][index],
                    samplers,
                    separate_uvs: true,
                }),
                alpha: modes[index],
            })
        };
        let frame = |draws, view, ao| Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: &details,
            material_uvs: &uvs,
            draws,
            lighting: Some(LightingFrame {
                radiance_3d: None,
                environment: None,
                material_decals: None,
                vertices: &legacy,
                uniforms: LightingUniforms {
                    camera_matrix: identity,
                    light_matrix: identity,
                    eye: [0.0, 0.0, 1.0, 1.0],
                    sun: [0.0, 0.0, 1.0, 0.0],
                    settings: [0.0, 0.0, view, 0.0],
                    local_light_count: [0; 4],
                    local_lights: Default::default(),
                    fog: Default::default(),
                    bloom: [0.0; 4],
                    grade: Default::default(),
                    ao: zeph_rhi::AoUniform {
                        settings: [0.75, ao, 0.0, 0.0],
                    },
                    view_depth: [0.0, 0.0, -1.0, 2.0],
                    height_fog: Default::default(),
                    shadow_cascades: ShadowCascadeUniform {
                        far_matrix: identity,
                        depth: [1.9, 2.1, 3.2, 4.0],
                        bias: [0.001, 0.001, 0.0, 0.0],
                    },
                    local_shadows: Default::default(),
                    sky_matrix: Default::default(),
                    environment_irradiance: Default::default(),
                    grade_ranges: Default::default(),
                    screen_edges: Default::default(),
                },
            }),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        let probe = |pixels: &[u8], x| {
            let i = (((extent.height / 4) * extent.width + x) * 4) as usize;
            <[u8; 4]>::try_from(&pixels[i..i + 4]).unwrap()
        };
        let original = draws(mask);
        let shaded = target.draw_rgba8(frame(&original, 0.0, 0.0))?;
        let red_pixel = probe(&shaded, 30);
        let blended_pixel = probe(&shaded, 112);
        assert_eq!(probe(&shaded, 15), [0, 0, 0, 255]);
        assert_eq!(probe(&shaded, 56), [0, 0, 0, 255]);
        assert!(red_pixel[0].abs_diff(232) <= 1, "{red_pixel:?}");
        assert_eq!(&red_pixel[1..3], &[0, 0]);
        assert!(blended_pixel[1].abs_diff(165) <= 1, "{blended_pixel:?}");
        assert!(blended_pixel[2].abs_diff(206) <= 1, "{blended_pixel:?}");

        let atlas = target.draw_rgba8(frame(&original, 1.0, 0.0))?;
        for tile in [0, extent.width / 2] {
            let receiver = probe(&atlas, tile + 6);
            assert!(receiver[0].abs_diff(137) <= 1, "{receiver:?}");
            for x in [9, 28, 56] {
                assert_eq!(probe(&atlas, tile + x), receiver);
            }
            let cutout_caster = probe(&atlas, tile + 15);
            assert!(cutout_caster[0].abs_diff(225) <= 1, "{cutout_caster:?}");
        }

        let ao = target.draw_rgba8(frame(&original, 9.0, 1.0))?;
        let contact = probe(&ao, 42);
        assert!(contact[0] <= 252, "{contact:?}");
        assert_eq!(probe(&ao, 94), [255; 4]);
        assert!(target.last_lighting_timings().unwrap()[4] > 0.0);
        assert_eq!(
            target
                .resources
                .lighting
                .as_ref()
                .unwrap()
                .cached_material_sets(),
            3
        );
        target.unload_texture(mask)?;
        assert_eq!(
            target
                .resources
                .lighting
                .as_ref()
                .unwrap()
                .cached_material_sets(),
            2
        );
        assert!(
            target
                .draw_rgba8(frame(&original, 0.0, 0.0))
                .unwrap_err()
                .to_string()
                .contains("invalid Vulkan texture handle")
        );
        let replacement = target.upload_texture(cutout())?;
        let updated = draws(replacement);
        let resized = vk::Extent2D {
            width: 133,
            height: 73,
        };
        resize_output(&mut target, resized)?;
        assert_eq!(
            target.draw_rgba8(frame(&updated, 9.0, 1.0))?.len(),
            133 * 73 * 4
        );
        resize_output(
            &mut target,
            vk::Extent2D {
                width: extent.width,
                height: extent.height,
            },
        )?;
        assert_eq!(target.draw_rgba8(frame(&updated, 0.0, 0.0))?, shaded);
        println!(
            "{anti_aliasing:?} HDR material red {red_pixel:?}, blend {blended_pixel:?}, AO contact {contact:?}"
        );
    }
    Ok(())
}
