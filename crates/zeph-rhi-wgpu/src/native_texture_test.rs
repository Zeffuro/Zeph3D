use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result};
use wgpu::util::DeviceExt;
use zeph_rhi::{Extent, TEXTURE_SET, TextureFormat, TextureUpload, Vertex};

use crate::{
    attachments::DEPTH_FORMAT,
    platform_backends,
    render::Pipelines,
    texture::{self, Textures},
};

const BASE: Extent = Extent {
    width: 12,
    height: 4,
};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_upload_samples_the_tail_mip_and_rejects_stale_handles() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut instance = wgpu::InstanceDescriptor::new_without_display_handle();
    instance.backends = platform_backends().with_env();
    instance.flags |= wgpu::InstanceFlags::VALIDATION;
    let instance = wgpu::Instance::new(instance);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
        ..Default::default()
    }))?;
    let info = adapter.get_info();
    println!("{} ({})", info.name, info.backend.to_str());

    let mut textures = Textures::new(&device);
    let pipelines = Pipelines::new(
        &device,
        wgpu::TextureFormat::Rgba8Unorm,
        textures.layout(),
        1,
    );
    let rgba_mips = [
        vec![0; 192],
        vec![0; 48],
        vec![0; 12],
        vec![40, 100, 220, 255],
    ];
    let upload = TextureUpload {
        extent: BASE,
        format: TextureFormat::Rgba8Unorm,
        mips: &rgba_mips,
    };
    let rgba = textures.upload(&device, &queue, upload)?;
    let sampled = sample_tail(&device, &queue, &pipelines.textured, textures.get(rgba)?)?;
    assert_eq!(sampled, [40, 100, 220, 255]);
    println!("RGBA8 1x1 mip: {sampled:?}");
    textures.unload(rgba)?;
    assert!(textures.get(rgba).is_err());
    assert!(textures.unload(rgba).is_err());

    if texture::supported(&adapter, &device, TextureFormat::Bc7Unorm) {
        // Mode 6 constant-color blocks with identical endpoints and zero indices.
        let black = (1_u128 << 6).to_le_bytes();
        let white = (((1_u128 << 65) - 1) ^ ((1_u128 << 6) - 1)).to_le_bytes();
        let bc_mips = [
            black.repeat(3),
            black.repeat(2),
            black.to_vec(),
            white.to_vec(),
        ];
        let upload = TextureUpload {
            extent: BASE,
            format: TextureFormat::Bc7Unorm,
            mips: &bc_mips,
        };
        let bc7 = textures.upload(&device, &queue, upload)?;
        assert!(textures.get(rgba).is_err());
        let sampled = sample_tail(&device, &queue, &pipelines.textured, textures.get(bc7)?)?;
        assert_eq!(sampled, [255; 4]);
        println!("BC7 1x1 mip: {sampled:?}");
        textures.unload(bc7)?;
    } else {
        println!("BC7 unavailable on this adapter");
    }
    Ok(())
}

fn sample_tail(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &wgpu::RenderPipeline,
    binding: &wgpu::BindGroup,
) -> Result<[u8; 4]> {
    let size = wgpu::Extent3d {
        width: 2,
        height: 2,
        depth_or_array_layers: 1,
    };
    let target = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let color = target(
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = target(DEPTH_FORMAT, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let color_view = color.create_view(&Default::default());
    let depth_view = depth.create_view(&Default::default());

    // The UV gradient selects the last mip even on this tiny framebuffer.
    let vertices = [
        [-1.0, -1.0, 0.5, 1.0],
        [3.0, -1.0, 0.5, 1.0],
        [-1.0, 3.0, 0.5, 1.0],
    ];
    let uv = [[0.0, 0.0], [128.0, 0.0], [0.0, 128.0]];
    let vertices = std::array::from_fn::<_, 3, _>(|index| Vertex {
        clip_position: vertices[index],
        color: [1.0; 4],
        uv: uv[index],
        ..Default::default()
    });
    let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT * size.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(TEXTURE_SET, binding, &[]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                rows_per_image: None,
            },
        },
        size,
    );
    let submission = queue.submit([encoder.finish()]);
    let pixel = readback.slice(..4);
    let (sender, receiver) = mpsc::channel();
    pixel.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(5)),
    })?;
    receiver
        .try_recv()
        .context("native mip readback callback did not run")??;
    let rgba: [u8; 4] = pixel.get_mapped_range()[..4].try_into()?;
    readback.unmap();
    Ok(rgba)
}
