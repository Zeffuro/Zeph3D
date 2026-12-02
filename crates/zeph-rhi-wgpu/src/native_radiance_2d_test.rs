use anyhow::Result;
use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, Extent, Frame, Options, TextureFormat, TextureUpload, Vertex,
    radiance_2d::{Block, Lighting},
};

use crate::WgpuOffscreen;

const EXTENT: Extent = Extent {
    width: 64,
    height: 40,
};

#[test]
#[ignore = "requires a native wgpu adapter with compute and GPU timestamps"]
fn native_radiance_2d_lights_sprites_and_preserves_alpha_and_overlays() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut target = WgpuOffscreen::new_with_options(
        EXTENT,
        Options {
            gpu_timing: true,
            validation: true,
            ..Default::default()
        },
    )?;
    let texture = target.upload_texture(TextureUpload {
        extent: Extent {
            width: 4,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &[vec![
            255, 255, 255, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
        ]],
    })?;
    let sprite = quad([-1.0, -1.0, 1.0, 1.0], 0.2, [1.0; 4]);
    let overlay = quad([0.5, 0.5, 1.0, 1.0], 0.8, [0.0, 0.0, 1.0, 1.0]);
    let vertices = [sprite, overlay];
    let draws = [
        Draw {
            first_vertex: 0,
            vertex_count: 6,
            texture: Some(DrawTexture::Sprite(texture)),
            alpha: AlphaMode::Opaque,
        },
        Draw {
            first_vertex: 6,
            vertex_count: 6,
            texture: Some(DrawTexture::ScreenOverlay(None)),
            alpha: AlphaMode::Opaque,
        },
    ];
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: vertices.as_flattened(),
        material_details: &[],
        material_uvs: &[],
        draws: &draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let baseline = target.draw_rgba8(frame)?;
    let block = Block {
        bounds: [19.0, 12.0, 29.0, 28.0],
        radiance: [0.75, 0.0, 0.0, 0.0],
    };
    let rest = [block];
    let moved = [Block {
        bounds: [45.0, 12.0, 55.0, 28.0],
        ..block
    }];
    let lighting = Lighting {
        probe_extent: EXTENT,
        canvas_view: EXTENT,
        canvas_size: [64.0, 40.0],
        ambient: [0.1; 3],
        blocks: &rest,
    };
    let lit = Frame {
        terrain: None,
        radiance_2d: Some(lighting),
        ..frame
    };
    let before = target.draw_rgba8(lit)?;
    let nanos = target.timed_frame(lit)?;
    assert!(nanos.is_finite() && nanos > 0.0);
    let after = target.draw_rgba8(Frame {
        terrain: None,
        radiance_2d: Some(Lighting {
            blocks: &moved,
            ..lighting
        }),
        ..frame
    })?;
    let remapped = target.draw_rgba8(Frame {
        terrain: None,
        radiance_2d: Some(Lighting {
            canvas_view: Extent {
                width: 64,
                height: 120,
            },
            ..lighting
        }),
        ..frame
    })?;
    let ambient = target.draw_rgba8(Frame {
        terrain: None,
        radiance_2d: Some(Lighting {
            blocks: &[],
            probe_extent: Extent {
                width: 33,
                height: 21,
            },
            ..lighting
        }),
        ..frame
    })?;
    assert_eq!(target.draw_rgba8(frame)?, baseline);

    let pixel = |image: &[u8], x, y| image.as_chunks::<4>().0[y * EXTENT.width as usize + x];
    for image in [&baseline, &before, &after, &ambient] {
        assert_eq!(pixel(image, 8, 20), [0, 0, 0, 255]);
        assert_eq!(pixel(image, 52, 5), [0, 0, 255, 255]);
    }
    assert_eq!(pixel(&baseline, 24, 20), [255; 4]);
    assert_eq!(pixel(&ambient, 24, 20), [89, 89, 89, 255]);
    let brighter = |red: u8, reference: u8| red.saturating_sub(reference) > 40;
    assert!(brighter(
        pixel(&before, 24, 20)[0],
        pixel(&after, 24, 20)[0]
    ));
    assert!(brighter(
        pixel(&after, 50, 20)[0],
        pixel(&before, 50, 20)[0]
    ));
    let projected_red = pixel(&remapped, 24, 15)[0];
    assert!(projected_red.abs_diff(pixel(&before, 24, 6)[0]) <= 1);
    assert!(brighter(pixel(&before, 24, 15)[0], projected_red));
    println!(
        "{} 2D radiance, rest {:?}, moved {:?}, span {nanos:.0} ns",
        target.render.adapter_name,
        pixel(&before, 24, 20),
        pixel(&after, 50, 20),
    );
    Ok(())
}

fn quad([left, bottom, right, top]: [f32; 4], depth: f32, color: [f32; 4]) -> [Vertex; 6] {
    [
        ([left, top], [0.0, 0.0]),
        ([left, bottom], [0.0, 1.0]),
        ([right, bottom], [1.0, 1.0]),
        ([left, top], [0.0, 0.0]),
        ([right, bottom], [1.0, 1.0]),
        ([right, top], [1.0, 0.0]),
    ]
    .map(|([x, y], uv)| Vertex {
        clip_position: [x, y, depth, 1.0],
        color,
        uv,
        ..Default::default()
    })
}
