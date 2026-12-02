use super::*;

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_material_alpha_preserves_cutoff_order_and_depth_across_aa_modes() -> Result<()> {
    let extent = Extent {
        width: 16,
        height: 16,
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
        let cutout = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 2,
                height: 1,
            },
            format: TextureFormat::Rgba8Srgb,
            mips: &[vec![255, 255, 255, 128, 255, 255, 255, 255]],
        })?;
        let surface = |x, depth, color| {
            quad(x, depth, color).map(|mut vertex| {
                vertex.normal_roughness[3] = 1.5;
                vertex.view_metallic[2] = 1.0;
                vertex
            })
        };
        let vertices = [
            surface([-1.0, 1.0], 0.55, [0.0, 1.0, 0.0, 0.5]),
            surface([-1.0, 1.0], 0.75, [1.0, 0.0, 0.0, 0.5]),
            quad([-1.0, 1.0], 0.2, [0.0, 0.0, 0.25, 1.0]),
            quad([0.5, 1.0], 0.9, [0.0, 0.0, 1.0, 1.0]),
            surface([-1.0, 0.0], 0.85, [1.0, 1.0, 0.0, 0.75]),
        ]
        .concat();
        let mut details = vec![MaterialDetailVertex::default(); vertices.len()];
        for detail in &mut details[24..30] {
            detail.alpha_cutoff = 0.5;
        }
        for detailed in [false, true] {
            let material = |base_color| {
                Some(if detailed {
                    DrawTexture::DetailedMaterial {
                        base_color,
                        metallic_roughness: white,
                        normal: white,
                        occlusion: white,
                        emissive: white,
                        samplers: [TextureSampler::default(); 5],
                        separate_uvs: false,
                    }
                } else {
                    DrawTexture::Material {
                        base_color,
                        metallic_roughness: white,
                        samplers: [TextureSampler::default(); 2],
                        separate_uvs: false,
                    }
                })
            };
            let draw = |first_vertex, alpha, texture| Draw {
                first_vertex,
                vertex_count: 6,
                alpha,
                texture,
            };
            let draws = [
                draw(12, AlphaMode::Opaque, None),
                draw(18, AlphaMode::Opaque, None),
                draw(24, AlphaMode::Mask, material(cutout)),
                draw(6, AlphaMode::Blend, material(white)),
                draw(0, AlphaMode::Blend, material(white)),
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
            let err = target
                .draw_rgba8(Frame {
                    material_details: &[],
                    ..frame
                })
                .unwrap_err();
            assert!(err.to_string().contains("material detail vertices"));
            let pixels = target.draw_rgba8(frame)?;
            let probe = |x| {
                let start = ((2 * extent.width + x) * 4) as usize;
                <[u8; 4]>::try_from(&pixels[start..start + 4]).unwrap()
            };
            let expected_blend = [0.13 * 0.25, 0.13 * 0.5, 0.25 * 0.25];
            let expected_mask = [0.13, 0.13, 0.0];
            println!(
                "{} detailed={detailed}: mask hole {:?}, mask kept {:?}, overlap {:?}, occluded {:?}",
                anti_aliasing.as_str(),
                probe(2),
                probe(6),
                probe(10),
                probe(14),
            );
            assert_linear_pixel(probe(2), expected_blend);
            assert_linear_pixel(probe(6), expected_mask);
            assert_linear_pixel(probe(10), expected_blend);
            assert_eq!(probe(14), [0, 0, 255, 255]);
            assert_eq!(target.draw_rgba8(frame)?, pixels);
        }
    }
    Ok(())
}

pub(super) fn assert_linear_pixel(actual: [u8; 4], linear: [f32; 3]) {
    let expected = linear.map(|channel| {
        let encoded = if channel <= 0.003_130_8 {
            12.92 * channel
        } else {
            1.055 * channel.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0).round() as u8
    });
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, b)| a.abs_diff(b) <= 1),
        "{actual:?} != {expected:?} in sRGB"
    );
    assert_eq!(actual[3], 255);
}
