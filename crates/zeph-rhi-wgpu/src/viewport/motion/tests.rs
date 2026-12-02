use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::Context;
use zeph_rhi::Frame;

use super::{super::WgpuViewport, *};

const TEST_EXTENT: Extent = Extent {
    width: 64,
    height: 64,
};
const CENTER: [u32; 2] = [32, 32];
const BACKGROUND: [u8; 4] = [18, 20, 26, 255];
const INVALID: [u8; 4] = [230, 36, 153, 255];
const STATIONARY: [u8; 4] = [128, 128, 128, 255];

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_motion_vectors_reproject_and_reject_depth() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let info = device.adapter_info();
    println!("{} ({})", info.name, info.backend.to_str());
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, TEST_EXTENT)?;
    assert!(viewport.motion.is_none());

    let vertices = quad([-0.7, -0.7, 0.7, 0.7], 0.5, [0.0; 2]);
    let report = viewport
        .draw_motion_debug_with_diagnostics(&vertices, true, Some(1))?
        .unwrap();
    assert_eq!(report.draw_calls, 2);
    let graph = report.graph.unwrap();
    let [upload, raster, display] = graph.passes() else {
        panic!("expected upload, raster and display");
    };
    assert_eq!(upload.writes().len(), 2);
    assert_eq!(raster.reads().len(), 3);
    assert_eq!(display.name(), zeph_rhi::MOTION_DISPLAY_PASS);
    let [(vectors, zeph_rhi::Usage::Sampled)] = display.reads() else {
        panic!("clip display samples only the motion target");
    };
    assert!(
        raster
            .writes()
            .contains(&(*vectors, zeph_rhi::Usage::ColorAttachment))
    );
    display_pixel(&viewport, CENTER, INVALID)?;
    display_pixel(&viewport, [1, 1], BACKGROUND)?;
    assert_eq!(vector_pixel(&viewport, CENTER)?, [0, 0, 0, 0xbc00]);
    assert_eq!(vector_pixel(&viewport, [1, 1])?, [0; 4]);

    submit(&mut viewport, &vertices, true)?;
    display_pixel(&viewport, CENTER, STATIONARY)?;
    assert_eq!(vector_pixel(&viewport, CENTER)?[2..], [0x3800, 0x3c00]);
    let index = viewport.motion.as_ref().unwrap().write_depth;
    assert!(viewport.draw_motion_debug(&vertices[..2], true).is_err());
    assert_eq!(viewport.motion.as_ref().unwrap().write_depth, index);

    let translated = quad([-0.575, -0.575, 0.825, 0.825], 0.5, [0.125; 2]);
    submit(&mut viewport, &translated, true)?;
    display_pixel(&viewport, CENTER, [255, 0, 128, 255])?;
    assert_eq!(
        vector_pixel(&viewport, CENTER)?,
        [0x2c00, 0xac00, 0x3800, 0x3c00]
    );
    let mut second_view = WgpuViewport::new(&adapter, &device, &queue, TEST_EXTENT)?;
    submit(&mut second_view, &vertices, true)?;
    display_pixel(&second_view, CENTER, INVALID)?;
    assert!(!viewport.resize(TEST_EXTENT)?);
    submit(&mut viewport, &vertices, true)?;
    display_pixel(&viewport, CENTER, STATIONARY)?;

    let occluder = quad([-0.25, -0.25, 0.25, 0.25], 0.75, [0.0; 2]);
    let occluded = [occluder, vertices].concat();
    submit(&mut viewport, &occluded, false)?;
    display_pixel(&viewport, CENTER, INVALID)?;
    submit(&mut viewport, &vertices, true)?;
    display_pixel(&viewport, CENTER, INVALID)?;
    assert_eq!(vector_pixel(&viewport, CENTER)?, [0, 0, 0, 0xbc00]);
    display_pixel(&viewport, [18, 32], STATIONARY)?;
    submit(&mut viewport, &vertices, true)?;
    display_pixel(&viewport, CENTER, STATIONARY)?;

    let empty = viewport
        .draw_motion_debug_with_diagnostics(&[], true, None)?
        .unwrap();
    assert_eq!(empty.draw_calls, 1);
    assert_eq!(empty.graph.unwrap().passes().len(), 2);
    display_pixel(&viewport, CENTER, BACKGROUND)?;
    submit(&mut viewport, &vertices, true)?;
    display_pixel(&viewport, CENTER, INVALID)?;
    let outside = quad([-0.7, -0.7, 0.7, 0.7], 0.5, [3.0, 0.0]);
    submit(&mut viewport, &outside, true)?;
    display_pixel(&viewport, CENTER, INVALID)?;
    let new_geometry = vertices.map(|vertex| MotionVertex {
        history_valid: 0,
        ..vertex
    });
    submit(&mut viewport, &new_geometry, true)?;
    display_pixel(&viewport, CENTER, INVALID)?;

    let prior = [
        [-0.75, -0.5, 0.25, 1.0],
        [0.75, -1.0, 1.5, 2.0],
        [-2.25, 2.0, 2.0, 4.0],
    ];
    let previous = prior.map(|clip| MotionVertex {
        current_clip: clip,
        previous_clip: clip,
        history_valid: 1,
    });
    let perspective = previous.map(|mut vertex| {
        vertex.current_clip[0] += 0.25;
        vertex
    });
    submit(&mut viewport, &previous, false)?;
    submit(&mut viewport, &perspective, true)?;
    display_pixel(&viewport, [24, 36], [255, 128, 128, 255])?;
    let vectors = vector_pixel(&viewport, [24, 36])?;
    assert!(vectors[0].abs_diff(0x2cc8) <= 1, "{vectors:?}");
    assert!(vectors[2].abs_diff(0x3790) <= 1, "{vectors:?}");
    assert_eq!(vectors[3], 0x3c00);

    assert!(viewport.resize(Extent {
        width: 80,
        height: 48,
    })?);
    assert!(viewport.motion.is_none());
    submit(&mut viewport, &vertices, true)?;
    display_pixel(&viewport, [40, 24], INVALID)?;
    submit(&mut viewport, &vertices, true)?;
    display_pixel(&viewport, [40, 24], STATIONARY)?;
    viewport.draw(Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    })?;
    submit(&mut viewport, &vertices, true)?;
    display_pixel(&viewport, [40, 24], INVALID)?;
    viewport.clear_motion();
    assert!(viewport.motion.is_none());
    submit(&mut viewport, &vertices, true)?;
    display_pixel(&viewport, [40, 24], INVALID)?;

    time_fixed_workload(&mut viewport)?;
    Ok(())
}

fn quad([left, bottom, right, top]: [f32; 4], depth: f32, delta: [f32; 2]) -> [MotionVertex; 6] {
    let [a, b, c, d] =
        [[left, bottom], [right, bottom], [left, top], [right, top]].map(|[x, y]| MotionVertex {
            current_clip: [x, y, depth, 1.0],
            previous_clip: [x - delta[0], y - delta[1], depth, 1.0],
            history_valid: 1,
        });
    [a, b, c, c, b, d]
}

fn submit(viewport: &mut WgpuViewport, vertices: &[MotionVertex], continuous: bool) -> Result<()> {
    assert!(viewport.draw_motion_debug(vertices, continuous)?);
    Ok(())
}

fn display_pixel(viewport: &WgpuViewport, point: [u32; 2], expected: [u8; 4]) -> Result<()> {
    let actual = read_pixel::<4>(viewport, viewport.display_view().texture(), point)?;
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(actual, expected)| actual.abs_diff(expected) <= 1),
        "pixel {point:?} expected {expected:?}, got {actual:?}"
    );
    Ok(())
}

fn vector_pixel(viewport: &WgpuViewport, point: [u32; 2]) -> Result<[u16; 4]> {
    let [a, b, c, d, e, f, g, h] = read_pixel(
        viewport,
        viewport.motion.as_ref().unwrap().vectors.texture(),
        point,
    )?;
    Ok([[a, b], [c, d], [e, f], [g, h]].map(u16::from_le_bytes))
}

fn read_pixel<const N: usize>(
    viewport: &WgpuViewport,
    texture: &wgpu::Texture,
    [x, y]: [u32; 2],
) -> Result<[u8; N]> {
    let device = &viewport.render.device;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Viewport motion test staging"),
        size: N as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d { x, y, z: 0 },
            ..texture.as_image_copy()
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: Default::default(),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let submission = viewport.render.queue.submit([encoder.finish()]);
    let slice = staging.slice(..);
    let (send, receive) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = send.send(result);
    });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(5)),
    })?;
    receive
        .try_recv()
        .context("missing motion readback callback")??;
    Ok(slice.get_mapped_range()[..N].try_into()?)
}

fn time_fixed_workload(viewport: &mut WgpuViewport) -> Result<()> {
    let extent = Extent {
        width: 960,
        height: 600,
    };
    viewport.resize(extent)?;
    let vertices: Vec<_> = (0..32)
        .flat_map(|index| {
            let x = -0.95 + (index % 8) as f32 * 0.24;
            let y = -0.95 + (index / 8) as f32 * 0.48;
            quad([x, y, x + 0.21, y + 0.42], 0.5, [0.0; 2])
        })
        .collect();
    for _ in 0..8 {
        submit(viewport, &vertices, true)?;
    }
    let drain = || wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(10)),
    };
    viewport.render.device.poll(drain())?;
    let start = Instant::now();
    for _ in 0..120 {
        submit(viewport, &vertices, true)?;
    }
    viewport.render.device.poll(drain())?;
    println!(
        "motion 960x600, 64 triangles, 120 frames: {:.3} ms/frame batch wall time",
        start.elapsed().as_secs_f64() * 1000.0 / 120.0
    );
    Ok(())
}
