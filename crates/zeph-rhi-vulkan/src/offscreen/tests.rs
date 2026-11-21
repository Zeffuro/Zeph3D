use anyhow::Result;
use zeph_rhi::{Draw, LightingFrame, LightingUniforms, LightingVertex, Vertex};

use super::*;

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
    let textures = [None, Some(texture), None, None];
    let draws = std::array::from_fn::<_, 4, _>(|index| Draw {
        first_vertex: (index * 6) as u32,
        vertex_count: 6,
        texture: textures[index],
    });
    let frame = Frame {
        clear: [0.0, 0.0, 0.25, 0.5],
        vertices: &vertices,
        draws: &draws,
        lighting: None,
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
        draws: &[
            Draw {
                first_vertex: 0,
                vertex_count: 6,
                texture: Some(texture),
            },
            Draw {
                first_vertex: 6,
                vertex_count: 6,
                texture: None,
            },
        ],
        lighting: None,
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
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let hdr = Frame {
        vertices: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            vertices: &lit_vertices,
            uniforms: LightingUniforms {
                camera_matrix: identity,
                light_matrix: identity,
                eye: [0.0, 0.0, 1.0, 1.0],
                sun: [0.0, 0.0, 1.0, 1.0],
                settings: [0.0, 0.0, 2.0, 0.0],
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
    Ok(())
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
