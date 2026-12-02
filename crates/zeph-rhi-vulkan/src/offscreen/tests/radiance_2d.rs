use super::*;
use zeph_rhi::radiance_2d::{Block, Lighting};

#[test]
#[ignore = "requires a native Vulkan graphics and compute queue"]
fn native_radiance_cascades_track_scene_changes_and_keep_overlays_unlit() -> Result<()> {
    let extent = Extent {
        width: 65,
        height: 49,
    };
    let mut target = VulkanOffscreen::new_with_options(
        extent,
        Options {
            validation: cfg!(target_os = "windows") || std::env::var_os("VK_LAYER_PATH").is_some(),
            ..Options::default()
        },
    )?;
    let atlas = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [255; 4])?;
    let sprite = quad([-1.0, 1.0], 0.25, [1.0; 4]).map(|mut vertex| {
        vertex.clip_position[1] = 2.0 * vertex.clip_position[1] - 1.0;
        vertex
    });
    let overlay = quad([-0.3, 0.3], 0.75, [0.0, 1.0, 0.0, 1.0]).map(|mut vertex| {
        vertex.clip_position[1] = 0.55 + 0.3 * vertex.clip_position[1];
        vertex
    });
    let vertices = [sprite, overlay].concat();
    let draws = [
        Draw {
            first_vertex: 0,
            vertex_count: 6,
            texture: Some(DrawTexture::Sprite(atlas)),
            alpha: AlphaMode::Opaque,
        },
        Draw {
            first_vertex: 6,
            vertex_count: 6,
            texture: Some(DrawTexture::ScreenOverlay(Some(atlas))),
            alpha: AlphaMode::Opaque,
        },
    ];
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
    let pixel = |pixels: &[u8], x: u32, y: u32| {
        let offset = ((y * extent.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
    };
    let red = [1.0, 0.0, 0.0, 0.0];
    let left = [Block {
        bounds: [3.0, 10.0, 16.0, 39.0],
        radiance: red,
    }];
    let right = [Block {
        bounds: [49.0, 10.0, 62.0, 39.0],
        radiance: red,
    }];
    let lighting = Lighting {
        probe_extent: Extent {
            width: 13,
            height: 11,
        },
        canvas_size: [65.0, 49.0],
        canvas_view: extent,
        ambient: [0.1; 3],
        blocks: &left,
    };
    let lit = |lighting| Frame {
        radiance_2d: Some(lighting),
        ..frame
    };

    let baseline = target.draw_rgba8(frame)?;
    let before = target.draw_rgba8(lit(lighting))?;
    let moved = target.draw_rgba8(lit(Lighting {
        blocks: &right,
        ..lighting
    }))?;
    assert_eq!(pixel(&baseline, 8, 24), [255; 4]);
    assert!(pixel(&before, 8, 24)[0].saturating_sub(pixel(&before, 56, 24)[0]) > 32);
    assert!(pixel(&moved, 56, 24)[0].saturating_sub(pixel(&moved, 8, 24)[0]) > 32);
    for pixels in [&baseline, &before, &moved] {
        assert_eq!(pixel(pixels, 32, 7), [0, 255, 0, 255]);
    }
    let resized = target.draw_rgba8(lit(Lighting {
        probe_extent: Extent {
            width: 19,
            height: 13,
        },
        ..lighting
    }))?;
    assert!(pixel(&resized, 8, 24)[0].saturating_sub(pixel(&resized, 56, 24)[0]) > 32);
    assert_eq!(target.draw_rgba8(lit(lighting))?, before);
    assert_eq!(target.draw_rgba8(frame)?, baseline);
    Ok(())
}
