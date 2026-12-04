use zeph_rhi::{
    AoUniform, IndexedTransparency, ResidentVisibilityInstances, VisibilityFrame,
    VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh, VisibilityView,
};

use super::material_alpha::assert_linear_pixel;
use super::*;

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_indexed_blend_orders_primitives_and_instances_across_aa_modes() -> Result<()> {
    let panel = |[left, right]: [f32; 2], depth, emission: [f32; 3]| {
        [[left, -0.75], [right, -0.75], [right, 0.75], [left, 0.75]].map(|[x, y]| {
            VisibilityMaterialVertex {
                position: [x, y, depth],
                color: [1.0, 1.0, 1.0, 0.5],
                normal_roughness: [0.0, 0.0, 1.0, 1.5],
                emissive_occlusion: [emission[0], emission[1], emission[2], 1.0],
                ..VisibilityMaterialVertex::default()
            }
        })
    };
    let red = [1.7, 0.0, 0.0];
    let green = [0.0, 0.8, 0.0];
    let blue = [0.0, 0.0, 0.35];
    let mesh = VisibilityMesh::new_textured(
        [
            panel([-0.9, 0.9], -0.2, red),
            panel([0.5, 0.9], 0.0, blue),
            panel([-0.9, 0.9], 0.2, green),
        ]
        .concat(),
        vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11],
    )?;
    let residents = |near_depth| {
        ResidentVisibilityInstances::new(
            [(0.24, 0.5), (near_depth, 0.8)]
                .map(|(z, alpha)| VisibilityInstance {
                    center_half_size: [0.0, 0.0, z, 0.8],
                    color: [1.0, 1.0, 1.0, alpha],
                })
                .to_vec(),
        )
    };
    let instances = residents(0.76)?;
    let tied = residents(0.24)?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let clear = [0.02, 0.03, 0.04, 1.0];
    let extent = Extent {
        width: 80,
        height: 48,
    };
    let sample = |pixels: &[u8], x| {
        let index = ((12 * extent.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[index..index + 4]).unwrap()
    };
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let source_over = |dst: [f32; 3], (src, alpha): ([f32; 3], f32)| {
        std::array::from_fn(|i| src[i] * alpha + dst[i] * (1.0 - alpha))
    };
    let layer = |color, texture_alpha: u8, instance_alpha| {
        (
            color,
            f32::from(texture_alpha) / 255.0 * 0.5 * instance_alpha,
        )
    };
    let layers = [
        layer(red, 128, 0.5),
        layer(green, 192, 0.5),
        layer(red, 128, 0.8),
        layer(green, 192, 0.8),
    ];
    let background = [clear[0], clear[1], clear[2]];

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
        let red_alpha = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 0, 0, 128])?;
        let green_alpha = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 0, 0, 192])?;
        let invisible = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0; 4])?;
        let white = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [255; 4])?;
        let black = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [0, 0, 0, 255])?;
        let draw = |first_vertex, alpha, base_color| Draw {
            first_vertex,
            vertex_count: 6,
            alpha,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color,
                metallic_roughness: black,
                normal: white,
                occlusion: black,
                emissive: white,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
        };
        let mixed = [
            draw(0, AlphaMode::Blend, red_alpha),
            draw(6, AlphaMode::Opaque, red_alpha),
            draw(12, AlphaMode::Blend, green_alpha),
        ];
        let blend_only = [mixed[0], draw(6, AlphaMode::Blend, invisible), mixed[2]];
        for (reverse, matrix, eye) in [
            (false, identity, [0.0, 0.0, 1.0, 1.0]),
            (
                true,
                [
                    [-1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, -1.0, 0.0],
                    [0.0, 0.0, 1.0, 1.0],
                ],
                [0.0, 0.0, -1.0, 1.0],
            ),
        ] {
            let view = VisibilityView::with_eye(matrix, eye)?;
            let make_frame = |draws, active, lighting| Frame {
                clear,
                vertices: &[],
                material_details: &[],
                material_uvs: &[],
                draws,
                lighting,
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
                visibility: Some(VisibilityFrame::with_mesh(view, &mesh, active)),
            };
            let expected = if reverse {
                layers.into_iter().rev().fold(background, source_over)
            } else {
                layers.into_iter().fold(background, source_over)
            };
            let expected_occluded = source_over(blue, layers[if reverse { 0 } else { 3 }]);
            let ties = [layers[0], layers[2], layers[1], layers[3]];
            let expected_tied = if reverse {
                ties.into_iter().rev().fold(background, source_over)
            } else {
                ties.into_iter().fold(background, source_over)
            };
            let side = if reverse { 17 } else { 62 };
            let lighting = LightingFrame {
                radiance_3d: None,
                environment: None,
                material_decals: None,
                vertices: &[],
                uniforms: LightingUniforms {
                    camera_matrix: matrix,
                    light_matrix: identity,
                    eye,
                    sun: [0.0, 0.0, 1.0, 0.0],
                    ..bytemuck::Zeroable::zeroed()
                },
            };
            let ao = LightingFrame {
                environment: None,
                uniforms: LightingUniforms {
                    ao: AoUniform {
                        settings: [0.7, 1.0, 0.0, 0.0],
                    },
                    ..lighting.uniforms
                },
                ..lighting
            };
            for hdr in [None, Some(lighting), Some(ao)] {
                let resolve = |rgb: [f32; 3]| {
                    if hdr.is_some() {
                        rgb.map(|x| (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14))
                    } else {
                        rgb
                    }
                };
                let frame = make_frame(&mixed, &instances, hdr);
                let pixels = target.draw_rgba8(frame)?;
                let overlap = sample(&pixels, 40);
                let occluded = sample(&pixels, side);
                println!(
                    "{} {anti_aliasing:?} reverse={reverse} HDR={} AO={} overlap {overlap:?} occluded {occluded:?}",
                    target.adapter_name(),
                    hdr.is_some(),
                    hdr.is_some_and(|lighting| lighting.uses_ao()),
                );
                assert_linear_pixel(overlap, resolve(expected));
                assert_linear_pixel(occluded, resolve(expected_occluded));

                let blended = target.draw_rgba8(make_frame(&blend_only, &instances, hdr))?;
                assert_linear_pixel(sample(&blended, side), resolve(expected));
                let coincident = target.draw_rgba8(make_frame(&blend_only, &tied, hdr))?;
                assert_linear_pixel(sample(&coincident, 40), resolve(expected_tied));
                let cleared = target.draw_rgba8(make_frame(&blend_only, &empty, hdr))?;
                assert_linear_pixel(sample(&cleared, 40), resolve(background));
                assert_eq!(target.draw_rgba8(frame)?, pixels);
            }

            let shadow = Some(LightingFrame {
                environment: None,
                uniforms: LightingUniforms {
                    settings: [0.0, 0.0, 1.0, 0.0],
                    ..lighting.uniforms
                },
                ..lighting
            });
            let with_caster = target.draw_rgba8(make_frame(&mixed, &instances, shadow))?;
            let no_caster = target.draw_rgba8(make_frame(&blend_only, &instances, shadow))?;
            let empty_shadow = target.draw_rgba8(make_frame(&blend_only, &empty, shadow))?;
            assert_ne!(with_caster, empty_shadow);
            assert_eq!(no_caster, empty_shadow);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_weighted_indexed_blend_composites_intersections_per_sample() -> Result<()> {
    let panel = |[left, right]: [f32; 2],
                 [bottom, top]: [f32; 2],
                 depths: [f32; 2],
                 emission: [f32; 3],
                 alpha| {
        [
            [left, bottom, depths[0]],
            [right, bottom, depths[1]],
            [right, top, depths[1]],
            [left, top, depths[0]],
        ]
        .map(|position| VisibilityMaterialVertex {
            position,
            color: [1.0, 1.0, 1.0, alpha],
            normal_roughness: [0.0, 0.0, 1.0, 1.0],
            emissive_occlusion: [emission[0], emission[1], emission[2], 1.0],
            surface: [0.0, 0.0, 0.5, 0.0],
            ..VisibilityMaterialVertex::default()
        })
    };
    let red = panel([-0.9, 0.9], [-0.8, 0.8], [-0.2, 0.2], [0.8, 0.0, 0.0], 0.5);
    let green = panel([-0.9, 0.9], [-0.8, 0.8], [0.2, -0.2], [0.0, 0.6, 0.0], 0.5);
    let blue = [0.0, 0.0, 0.4];
    let opaque = panel([0.0, 0.8], [-0.8, 0.8], [0.25; 2], blue, 1.0);
    let mask = panel([-0.8, -0.5], [0.0, 0.7], [0.25; 2], blue, 1.0);
    let cutout = panel([-0.8, -0.5], [-0.7, 0.0], [0.25; 2], blue, 0.0);
    let mesh = |order: [u16; 5]| {
        VisibilityMesh::new_textured(
            [red, green, opaque, mask, cutout].concat(),
            order
                .into_iter()
                .flat_map(|panel| [0, 1, 2, 0, 2, 3].map(|index| 4 * panel + index))
                .collect(),
        )
    };
    let original = mesh([0, 1, 2, 3, 4])?;
    let permuted = mesh([1, 0, 2, 3, 4])?;
    let residents = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.5, 1.0],
        color: [1.0; 4],
    }])?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let eye = [0.0, 0.0, 1.0, 1.0];
    let view = VisibilityView::with_eye(identity, eye)?;
    let lighting = LightingFrame {
        radiance_3d: None,
        environment: None,
        material_decals: None,
        vertices: &[],
        uniforms: LightingUniforms {
            camera_matrix: identity,
            light_matrix: identity,
            eye,
            sun: [0.0, 0.0, 1.0, 0.0],
            ..bytemuck::Zeroable::zeroed()
        },
    };
    let ao = LightingFrame {
        environment: None,
        uniforms: LightingUniforms {
            ao: AoUniform {
                settings: [0.7, 1.0, 0.0, 0.0],
            },
            ..lighting.uniforms
        },
        ..lighting
    };
    let extent = Extent {
        width: 81,
        height: 48,
    };
    let clear = [0.0, 0.0, 0.0, 1.0];
    let sample = |pixels: &[u8], x: usize, y: usize| {
        let index = (y * extent.width as usize + x) * 4;
        <[u8; 4]>::try_from(&pixels[index..index + 4]).unwrap()
    };
    let mut unfiltered = Vec::new();
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Fxaa, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                gpu_timing: true,
                validation: cfg!(target_os = "windows"),
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let black = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 0, 0, 255])?;
        let white = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [255; 4])?;
        let mut support = crate::oit::OitCache::default();
        let valid = target.resources.pipelines.oit_config(target.extent, false);
        let unsupported = crate::oit::OitConfig {
            extent: vk::Extent2D {
                width: u32::MAX,
                ..target.extent
            },
            ..valid
        };
        assert_eq!(
            support.mode(&target.gpu, unsupported)?,
            IndexedTransparency::Sorted
        );
        assert_eq!(
            support.mode(&target.gpu, valid)?,
            IndexedTransparency::Weighted
        );
        let draws = [
            AlphaMode::Blend,
            AlphaMode::Blend,
            AlphaMode::Opaque,
            AlphaMode::Mask,
            AlphaMode::Mask,
        ]
        .into_iter()
        .enumerate()
        .map(|(index, alpha)| Draw {
            first_vertex: index as u32 * 6,
            vertex_count: 6,
            alpha,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: black,
                metallic_roughness: black,
                normal: white,
                occlusion: black,
                emissive: white,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
        })
        .collect::<Vec<_>>();
        for (scene, hdr) in [None, Some(lighting), Some(ao)].into_iter().enumerate() {
            let frame = |mesh, instances, mode| Frame {
                clear,
                vertices: &[],
                material_details: &[],
                material_uvs: &[],
                draws: &draws,
                lighting: hdr,
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
                visibility: Some(
                    VisibilityFrame::with_mesh(view, mesh, instances).with_transparency(mode),
                ),
            };
            let render = frame(&original, &residents, IndexedTransparency::Weighted);
            let pixels = target.draw_rgba8(render)?;
            match anti_aliasing {
                AntiAliasing::Off => unfiltered.push(pixels.clone()),
                AntiAliasing::Fxaa => assert_ne!(pixels, unfiltered[scene]),
                AntiAliasing::Msaa4x => {}
                AntiAliasing::Taa => unreachable!("native Vulkan weighted fixture uses spatial AA"),
            }
            let reversed =
                target.draw_rgba8(frame(&permuted, &residents, IndexedTransparency::Weighted))?;
            let largest_difference = pixels
                .iter()
                .zip(&reversed)
                .map(|(&a, &b)| a.abs_diff(b))
                .max()
                .unwrap_or_default();
            assert!(
                largest_difference <= 1,
                "{anti_aliasing:?} scene {scene}: weighted draw order changed a channel by {largest_difference} code values",
            );
            let tone_map = |rgb: [f32; 3]| {
                if hdr.is_some() {
                    rgb.map(|x| (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14))
                } else {
                    rgb
                }
            };
            assert_linear_pixel(sample(&pixels, 66, 12), tone_map(blue));
            assert_linear_pixel(sample(&pixels, 15, 12), tone_map(blue));
            let x = 2.0 * 15.5 / extent.width as f32 - 1.0;
            let z = 0.2 * x / 0.9;
            let weight = |z: f32| 0.0625 + 0.9375 * z * z;
            let red = weight(0.5 + z);
            let green = weight(0.5 - z);
            assert_linear_pixel(
                sample(&pixels, 15, 36),
                tone_map([0.6 * red / (red + green), 0.45 * green / (red + green), 0.0]),
            );
            if anti_aliasing == AntiAliasing::Msaa4x {
                assert_linear_pixel(sample(&pixels, 40, 12), tone_map([0.15, 0.1125, 0.2]));
            }
            let cleared =
                target.draw_rgba8(frame(&original, &empty, IndexedTransparency::Weighted))?;
            assert_linear_pixel(sample(&cleared, 15, 36), clear[..3].try_into().unwrap());
            assert_eq!(target.draw_rgba8(render)?, pixels);
            let sorted =
                target.draw_rgba8(frame(&original, &residents, IndexedTransparency::Sorted))?;
            let sorted_reversed =
                target.draw_rgba8(frame(&permuted, &residents, IndexedTransparency::Sorted))?;
            assert_ne!(sample(&sorted, 30, 12), sample(&sorted_reversed, 30, 12));
            assert_eq!(target.draw_rgba8(render)?, pixels);
            assert!(target.timed_frame(render)? > 0.0);
            println!(
                "{} {anti_aliasing:?} HDR={} AO={} crossing {:?} edge {:?}",
                target.adapter_name(),
                hdr.is_some(),
                hdr.is_some_and(|lighting| lighting.uses_ao()),
                sample(&pixels, 15, 36),
                sample(&pixels, 40, 12),
            );
            resize_output(
                &mut target,
                vk::Extent2D {
                    width: 83,
                    height: 50,
                },
            )?;
            assert_eq!(target.draw_rgba8(render)?.len(), 83 * 50 * 4);
            resize_output(
                &mut target,
                vk::Extent2D {
                    width: extent.width,
                    height: extent.height,
                },
            )?;
            assert_eq!(target.draw_rgba8(render)?, pixels);
        }
        target.unload_texture(black)?;
        target.unload_texture(white)?;
    }
    Ok(())
}
