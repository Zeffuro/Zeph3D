use bytemuck::Zeroable;

use super::*;

#[test]
#[ignore = "requires a native Vulkan adapter with 4x MSAA"]
fn native_ascii_preserves_raster_and_hdr_hud_pixels_in_all_modes() -> Result<()> {
    let extent = Extent {
        width: 97,
        height: 57,
    };
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Fxaa, AntiAliasing::Msaa4x] {
        let options = Options {
            anti_aliasing,
            validation: cfg!(target_os = "windows"),
            ..Options::default()
        };
        let mut regular = VulkanOffscreen::new_with_options(extent, options)?;
        assert_eq!(regular.anti_aliasing(), anti_aliasing);
        let expected = render_hud(&mut regular, extent)?;
        for source in [
            ascii::Source::Color,
            ascii::Source::Depth,
            ascii::Source::Contour,
        ] {
            let mut glyphs = VulkanOffscreen::new_with_ascii_source(extent, options, source)?;
            assert_eq!(glyphs.anti_aliasing(), anti_aliasing);
            assert_eq!(
                render_hud(&mut glyphs, extent)?,
                expected,
                "{source:?} at {anti_aliasing:?}"
            );
        }
    }
    Ok(())
}

fn render_hud(target: &mut VulkanOffscreen, extent: Extent) -> Result<[[[u8; 4]; 4]; 2]> {
    let bitmap = upload_texel(target, TextureFormat::Rgba8Srgb, [0, 255, 0, 255])?;
    let image = upload_texel(target, TextureFormat::Rgba8Srgb, [0, 0, 255, 128])?;
    let vertices = [
        quad([-0.9, -0.35], 1.0, [0.25, 0.0, 0.0, 1.0]),
        quad([-0.25, 0.0], 1.0, [1.0; 4]),
        quad([0.0, 0.9], 0.5, [0.25, 0.0, 0.0, 1.0]),
        quad([0.2, 0.7], 1.0, [1.0; 4]),
    ]
    .concat();
    let draw = |first_vertex, alpha, texture| Draw {
        first_vertex,
        vertex_count: 6,
        alpha,
        texture,
    };
    let draws = [
        draw(0, AlphaMode::Opaque, Some(DrawTexture::ScreenOverlay(None))),
        draw(
            6,
            AlphaMode::Opaque,
            Some(DrawTexture::ScreenOverlay(Some(bitmap))),
        ),
        draw(
            12,
            AlphaMode::Opaque,
            Some(DrawTexture::ScreenOverlay(None)),
        ),
        draw(
            18,
            AlphaMode::Blend,
            Some(DrawTexture::FilteredScreenOverlay(image)),
        ),
    ];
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
    let probes = |pixels: &[u8]| {
        [20, 43, 70, 90].map(|x| {
            let offset = ((extent.height / 4 * extent.width + x) * 4) as usize;
            <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
        })
    };
    let raster = probes(&target.draw_rgba8(frame)?);
    let mut uniforms = LightingUniforms::zeroed();
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    uniforms.camera_matrix = identity;
    uniforms.light_matrix = identity;
    uniforms.sun = [0.0, 0.0, 1.0, 0.0];
    uniforms.view_depth = [0.0, 0.0, -1.0, 2.0];
    let mut hdr_draws = draws;
    hdr_draws[0].texture = None;
    let hdr = probes(&target.draw_rgba8(Frame {
        draws: &hdr_draws,
        lighting: Some(LightingFrame {
            radiance_3d: None,
            vertices: &[],
            uniforms,
            environment: None,
            material_decals: None,
        }),
        ..frame
    })?);
    for pixels in [raster, hdr] {
        assert!(matches!(pixels[0], [136..=138, 0, 0, 255]), "{pixels:?}");
        assert_eq!(pixels[1], [0, 255, 0, 255]);
        assert!(
            matches!(pixels[2], [98..=100, 0, 187..=189, 255]),
            "{pixels:?}"
        );
        assert_eq!(pixels[3], pixels[0]);
    }
    Ok([raster, hdr])
}
