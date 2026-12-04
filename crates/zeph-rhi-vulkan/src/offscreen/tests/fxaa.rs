use super::*;

#[test]
#[ignore = "requires native Vulkan with timestamps and the validation layer on Windows"]
fn native_fxaa_preserves_flat_color_alpha_and_overlays_after_filtering() -> Result<()> {
    let extent = Extent {
        width: 65,
        height: 41,
    };
    let pixel = |pixels: &[u8], x, y| {
        let index = ((y * extent.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[index..index + 4]).unwrap()
    };
    let triangle = [[-0.8, -0.5], [0.8, -0.48], [-0.41, 0.62]].map(|[x, y]| Vertex {
        clip_position: [x, y, 0.7, 1.0],
        color: [0.25, 0.5, 0.75, 1.0],
        ..Default::default()
    });
    let lit = triangle.map(|vertex| LightingVertex {
        position: vertex.clip_position[..3].try_into().unwrap(),
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.25, 0.5, 0.75, 0.0],
        roughness: 0.5,
        emission: 4.0,
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let lighting = LightingFrame {
        radiance_3d: None,
        environment: None,
        material_decals: None,
        vertices: &lit,
        uniforms: LightingUniforms {
            camera_matrix: identity,
            light_matrix: identity,
            eye: [0.0, 0.0, 1.0, 1.0],
            sun: [0.0, 0.0, 1.0, 0.0],
            bloom: [0.4, 0.2, 0.0, 0.0],
            ..bytemuck::Zeroable::zeroed()
        },
    };
    let rect = |x, y: [f32; 2], depth, color| {
        quad(x, depth, color).map(|mut vertex| {
            vertex.clip_position[1] = y[0] + (y[1] - y[0]) * vertex.clip_position[1];
            vertex
        })
    };
    let glyph_quad = rect([-0.95, -0.15], [0.67, 0.95], 0.95, [1.0; 4]);
    let world_sprite_quad = rect([0.6, 0.95], [0.65, 0.9], 0.8, [1.0; 4]);
    let solid_quad = rect([0.0, 0.42], [0.67, 0.95], 0.9, [0.25, 0.0, 0.0, 1.0]);
    let behind_quad = rect([-0.45, -0.25], [-0.2, 0.1], 0.2, [1.0, 1.0, 0.0, 1.0]);
    let mut baseline: Option<[Vec<u8>; 3]> = None;
    for mode in [AntiAliasing::Off, AntiAliasing::Fxaa] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing: mode,
                gpu_timing: true,
                validation: cfg!(target_os = "windows")
                    || std::env::var_os("VK_LAYER_PATH").is_some(),
            },
        )?;
        assert_eq!(target.anti_aliasing(), mode);
        assert!(target.resources.raster.multisampled_color.is_none());
        assert_eq!(
            multisample::negotiate(
                &target.gpu,
                OFFSCREEN_FORMAT,
                vk::Extent2D {
                    width: u32::MAX,
                    ..target.extent
                },
                AntiAliasing::Fxaa,
            )?,
            AntiAliasing::Off
        );
        assert_eq!(
            multisample::negotiate(
                &target.gpu,
                vk::Format::R32G32B32A32_UINT,
                target.extent,
                AntiAliasing::Fxaa,
            )?,
            AntiAliasing::Off
        );
        let glyph = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 2,
                height: 1,
            },
            format: TextureFormat::Rgba8Srgb,
            mips: &[vec![0, 255, 0, 255, 255, 0, 0, 0]],
        })?;
        let sprite = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 0, 255, 255])?;
        let draw = |first_vertex, vertex_count, texture| Draw {
            first_vertex,
            vertex_count,
            texture,
            alpha: AlphaMode::Opaque,
        };
        let positions = [
            triangle.as_slice(),
            &glyph_quad,
            &world_sprite_quad,
            &solid_quad,
            &behind_quad,
        ]
        .concat();
        let ldr_draws = [
            draw(0, 3, None),
            draw(3, 6, Some(DrawTexture::ScreenOverlay(Some(glyph)))),
            draw(9, 6, Some(DrawTexture::Sprite(sprite))),
            draw(15, 6, Some(DrawTexture::ScreenOverlay(None))),
            draw(21, 6, Some(DrawTexture::ScreenOverlay(None))),
        ];
        let ldr = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &positions,
            draws: &ldr_draws,
            material_details: &[],
            material_uvs: &[],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        let hdr_vertices = [glyph_quad, solid_quad].concat();
        let hdr_draws = [
            draw(0, 6, Some(DrawTexture::Sprite(glyph))),
            draw(6, 6, None),
        ];
        let hdr = Frame {
            vertices: &hdr_vertices,
            draws: &hdr_draws,
            lighting: Some(lighting),
            ..ldr
        };
        let translucent = triangle.map(|mut vertex| {
            vertex.color[3] = 0.75;
            vertex
        });
        let alpha_edge = Frame {
            clear: [0.0, 0.0, 0.0, 0.25],
            vertices: &translucent,
            draws: &ldr_draws[..1],
            ..ldr
        };
        let ldr_pixels = target.draw_rgba8(ldr)?;
        let hdr_pixels = target.draw_rgba8(hdr)?;
        let alpha_pixels = target.draw_rgba8(alpha_edge)?;
        let opaque_flat = pixel(&ldr_pixels, 22, 21);
        assert!(matches!(
            opaque_flat,
            [136..=138, 187..=189, 224..=225, 255]
        ));
        assert_eq!(pixel(&ldr_pixels, 57, 4), [0, 0, 255, 255]);
        assert!(matches!(pixel(&alpha_pixels, 22, 21)[3], 191..=192));
        assert!(matches!(pixel(&alpha_pixels, 0, 0)[3], 63..=64));
        for pixels in [&ldr_pixels, &hdr_pixels] {
            assert_eq!(pixel(pixels, 7, 4), [0, 255, 0, 255]);
            assert_eq!(pixel(pixels, 14, 4), [0, 255, 0, 255]);
            assert!(matches!(pixel(pixels, 15, 4)[1], 0..=50));
            assert!(matches!(pixel(pixels, 38, 4), [136..=138, 0, 0, 255]));
        }
        let coverage = glyph_quad.map(|mut vertex| {
            vertex.uv = [0.375, 0.5];
            vertex
        });
        for lighting in [None, hdr.lighting] {
            let mut glyph_draw = Draw {
                alpha: AlphaMode::Blend,
                ..draw(0, 6, Some(DrawTexture::ScreenOverlay(Some(glyph))))
            };
            let nearest = target.draw_rgba8(Frame {
                vertices: &coverage,
                draws: &[glyph_draw],
                lighting,
                ..ldr
            })?;
            glyph_draw.texture = Some(DrawTexture::FilteredScreenOverlay(glyph));
            let linear = target.draw_rgba8(Frame {
                vertices: &coverage,
                draws: &[glyph_draw],
                lighting,
                ..ldr
            })?;
            assert_eq!(pixel(&nearest, 7, 4), [0, 255, 0, 255]);
            assert!(matches!(
                pixel(&linear, 7, 4),
                [80..=150, 160..=230, 0, 255]
            ));
            assert_eq!(pixel(&linear, 57, 4), pixel(&nearest, 57, 4));
        }
        assert!(target.timed_frame(ldr)? > 0.0);
        assert!(target.timed_frame(hdr)? > 0.0);
        let timings = target.last_lighting_timings().expect("HDR pass timings");
        assert!(timings[2] > 0.0 && timings[3] > 0.0);
        assert_eq!(target.draw_rgba8(ldr)?, ldr_pixels);
        assert_eq!(target.draw_rgba8(hdr)?, hdr_pixels);
        if let Some([old_ldr, old_hdr, old_alpha]) = &baseline {
            for (name, old, new) in [
                ("LDR", old_ldr, &ldr_pixels),
                ("HDR+bloom", old_hdr, &hdr_pixels),
            ] {
                let changed = old
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(new.as_chunks::<4>().0)
                    .filter(|(before, after)| before != after)
                    .count();
                println!(
                    "{} {name}: {changed} pixels filtered",
                    target.adapter_name()
                );
                assert!(changed > 20);
                for y in 2..6 {
                    for x in 3..15 {
                        assert_eq!(pixel(new, x, y)[1], pixel(old, x, y)[1]);
                    }
                    for x in 32..47 {
                        assert_eq!(pixel(new, x, y)[1..], pixel(old, x, y)[1..]);
                    }
                }
                assert_eq!(pixel(new, 22, 21), pixel(old, 22, 21));
            }
            assert_eq!(&alpha_pixels, old_alpha);
            resize_output(
                &mut target,
                vk::Extent2D {
                    width: 71,
                    height: 43,
                },
            )?;
            assert_eq!(target.draw_rgba8(hdr)?.len(), 71 * 43 * 4);
            resize_output(
                &mut target,
                vk::Extent2D {
                    width: extent.width,
                    height: extent.height,
                },
            )?;
            assert_eq!(target.draw_rgba8(ldr)?, ldr_pixels);
            assert_eq!(target.draw_rgba8(hdr)?, hdr_pixels);
        } else {
            baseline = Some([ldr_pixels, hdr_pixels, alpha_pixels]);
        }
    }
    Ok(())
}
