use super::*;

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_sprite_blend_preserves_fractional_alpha_and_world_depth() -> Result<()> {
    let extent = Extent {
        width: 65,
        height: 41,
    };
    let pixels_at = |pixels: &[u8]| {
        [12, 25, 32, 49].map(|x| {
            let offset = ((21 * extent.width + x) * 4) as usize;
            <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
        })
    };
    let vertices = [
        quad([-0.12, 0.12], 0.55, [0.0, 1.0, 0.0, 1.0]),
        quad([-0.80, 0.35], 0.30, [1.0, 0.0, 0.0, 0.5]),
        quad([-0.35, 0.80], 0.80, [0.0, 0.0, 1.0, 0.75]),
    ]
    .map(|vertices| {
        vertices.map(|mut vertex| {
            vertex.clip_position[1] = -0.55 + 1.19 * vertex.clip_position[1];
            vertex
        })
    })
    .concat();
    let far = 0.5 * (128.0 / 255.0);
    let near = 0.75 * (128.0 / 255.0);
    let encode = |[r, g, b, a]: [f32; 4]| {
        let srgb = |x: f32| (1.055 * x.powf(1.0 / 2.4) - 0.055).max(0.0);
        [srgb(r), srgb(g), srgb(b), a].map(|value| (value * 255.0).round() as u8)
    };
    let expected = [
        [far, 0.0, 0.0, 1.0],
        [far * (1.0 - near), 0.0, near, 1.0],
        [0.0, 1.0 - near, near, 1.0],
        [0.0, 0.0, near, 1.0],
    ]
    .map(encode);
    let mut unfiltered = Vec::new();
    for mode in [AntiAliasing::Off, AntiAliasing::Msaa4x, AntiAliasing::Fxaa] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing: mode,
                validation: cfg!(target_os = "windows")
                    || std::env::var_os("VK_LAYER_PATH").is_some(),
                ..Options::default()
            },
        )?;
        assert_eq!(target.anti_aliasing(), mode);
        let texture = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [255, 255, 255, 128])?;
        let sprite = Some(DrawTexture::Sprite(texture));
        let draws = std::array::from_fn::<_, 3, _>(|index| Draw {
            first_vertex: index as u32 * 6,
            vertex_count: 6,
            texture: sprite,
            alpha: if index == 0 {
                AlphaMode::Opaque
            } else {
                AlphaMode::Blend
            },
        });
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            draws: &draws,
            material_details: &[],
            material_uvs: &[],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        let pixels = target.draw_rgba8(frame)?;
        let probes = pixels_at(&pixels);
        println!(
            "{} {mode:?} sprite probes {probes:?}",
            target.adapter_name()
        );
        for (actual, expected) in probes.into_iter().zip(expected) {
            for (actual, expected) in actual.into_iter().zip(expected) {
                assert!(actual.abs_diff(expected) <= 2, "{actual} != {expected}");
            }
        }

        let reversed = [draws[0], draws[2], draws[1]];
        let reverse = target.draw_rgba8(Frame {
            draws: &reversed,
            ..frame
        })?;
        let reversed_overlap = pixels_at(&reverse)[1];
        let expected = encode([far, 0.0, near * (1.0 - far), 1.0]);
        assert!(
            reversed_overlap
                .into_iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 2),
            "{reversed_overlap:?} != {expected:?}"
        );

        let cutout = draws.map(|draw| Draw {
            alpha: AlphaMode::Opaque,
            ..draw
        });
        assert_eq!(
            pixels_at(&target.draw_rgba8(Frame {
                draws: &cutout,
                ..frame
            })?),
            [
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [0, 255, 0, 255],
                [0, 0, 0, 255]
            ],
        );
        if mode == AntiAliasing::Off {
            unfiltered = pixels;
        } else {
            let changed = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .zip(unfiltered.as_chunks::<4>().0)
                .filter(|(new, old)| new != old)
                .count();
            println!("{mode:?} changed {changed} pixels on an opaque background");
            assert!(changed > 20);
            assert_eq!(probes, pixels_at(&unfiltered));
        }
    }
    Ok(())
}
