use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result};
use wgpu::util::DeviceExt;
use zeph_rhi::{
    AlphaMode, AntiAliasing, Draw, DrawTexture, Extent, Frame, Options, TEXTURE_SET, TextureFormat,
    TextureUpload, Vertex,
};

use crate::{
    WgpuOffscreen, WgpuViewport,
    attachments::DEPTH_FORMAT,
    gpu_errors, platform_backends,
    render::Pipelines,
    texture::{self, Textures},
};

const BASE: Extent = Extent {
    width: 12,
    height: 4,
};

#[test]
#[ignore = "requires a native wgpu adapter with 4x MSAA"]
fn native_sprite_blend_respects_depth_and_antialiasing() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let size = Extent {
        width: 64,
        height: 64,
    };
    let sprite = [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]];
    let blocker = [[-0.95, -0.65], [-0.35, -0.65], [-0.95, -0.05]];
    let triangle = |points: [[f32; 2]; 3], z, color| {
        points.map(|[x, y]| Vertex {
            clip_position: [x, y, z, 1.0],
            color,
            uv: [0.5; 2],
            ..Default::default()
        })
    };
    let vertices = [
        triangle(blocker, 0.9, [0.0, 0.0, 1.0, 1.0]),
        triangle(sprite, 0.95, [1.0, 1.0, 1.0, 0.5]),
        triangle(sprite, 0.3, [1.0, 0.0, 0.0, 0.5]),
        triangle(sprite, 0.6, [0.0, 1.0, 0.0, 1.0]),
    ];
    let mips = [vec![255, 255, 255, 128]];
    let upload = || TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &mips,
    };
    let draws = |handle| {
        std::array::from_fn::<_, 4, _>(|index| Draw {
            first_vertex: u32::try_from(index).unwrap() * 3,
            vertex_count: 3,
            texture: (index > 0).then_some(DrawTexture::Sprite(handle)),
            alpha: if index >= 2 {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            },
        })
    };
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: vertices.as_flattened(),
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let pixel = |image: &[u8], x: usize, y: usize| image.as_chunks::<4>().0[y * 64 + x];
    let mut sharp = Vec::new();
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x, AntiAliasing::Fxaa] {
        let mut target = WgpuOffscreen::new_with_options(
            size,
            Options {
                validation: true,
                anti_aliasing,
                ..Default::default()
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let texture = target.upload_texture(upload())?;
        let sorted = draws(texture);
        let image = target.draw_rgba8(Frame {
            draws: &sorted,
            ..frame
        })?;
        let overlap = pixel(&image, 22, 44);
        assert!(
            overlap[0].abs_diff(99) <= 2 && overlap[1].abs_diff(188) <= 2,
            "{anti_aliasing:?} far-to-near overlap: {overlap:?}"
        );
        assert_eq!(overlap[2..], [0, 255]);
        assert_eq!(pixel(&image, 8, 45), [0, 0, 255, 255]);
        assert_eq!(pixel(&image, 58, 8), [0, 0, 0, 255]);

        let mut reversed = sorted;
        reversed.swap(2, 3);
        let image_reversed = target.draw_rgba8(Frame {
            draws: &reversed,
            ..frame
        })?;
        let reverse_overlap = pixel(&image_reversed, 22, 44);
        assert!(
            reverse_overlap[0].abs_diff(137) <= 2 && reverse_overlap[1].abs_diff(165) <= 2,
            "{anti_aliasing:?} near-to-far overlap: {reverse_overlap:?}"
        );
        assert_eq!(reverse_overlap[2..], [0, 255]);
        assert_eq!(pixel(&image_reversed, 8, 45), [0, 0, 255, 255]);

        let render = &target.render;
        let mut viewport = WgpuViewport::new_with_anti_aliasing(
            &render.adapter,
            &render.device,
            &render.queue,
            size,
            anti_aliasing,
        )?;
        let texture = viewport.upload_texture(upload())?;
        let report = gpu_errors(&render.device, "validating blended sprite viewport", || {
            viewport.draw_with_diagnostics(
                Frame {
                    draws: &draws(texture),
                    ..frame
                },
                1,
            )
        })??;
        assert_eq!(report.blended_draw_calls, 2);
        assert_eq!(report.textured_draw_calls, 3);
        let fxaa = anti_aliasing == AntiAliasing::Fxaa;
        assert_eq!(report.draw_calls, 4 + usize::from(fxaa));
        assert_eq!(
            report.passes,
            if fxaa {
                &["Draw", "FXAA"][..]
            } else {
                &["Draw"]
            }
        );
        let changed_edge_pixels = if anti_aliasing == AntiAliasing::Off {
            sharp = image;
            0
        } else {
            let changed = (40..60)
                .flat_map(|x| (x - 2..=x + 2).map(move |y| (x, y)))
                .filter(|&(x, y)| pixel(&image, x, y) != pixel(&sharp, x, y))
                .count();
            assert!(changed > 0, "{anti_aliasing:?} kept the sharp sprite edges");
            changed
        };
        let info = render.adapter.get_info();
        println!(
            "{} ({}) {anti_aliasing:?}: overlap {overlap:?}, reversed {reverse_overlap:?}, {changed_edge_pixels} changed edge pixels, two blends, passes {:?}",
            info.name,
            info.backend.to_str(),
            report.passes,
        );
    }
    Ok(())
}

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

    let mut textures = Textures::new(&adapter, &device);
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
    let rgba_upload = TextureUpload {
        extent: BASE,
        format: TextureFormat::Rgba8Unorm,
        mips: &rgba_mips,
    };
    // Mode 6 constant-color blocks with identical endpoints and zero indices.
    let black = (1_u128 << 6).to_le_bytes();
    let white = (((1_u128 << 65) - 1) ^ ((1_u128 << 6) - 1)).to_le_bytes();
    let bc_mips = [
        black.repeat(3),
        black.repeat(2),
        black.to_vec(),
        white.to_vec(),
    ];
    let bc_upload = TextureUpload {
        extent: BASE,
        format: TextureFormat::Bc7Unorm,
        mips: &bc_mips,
    };
    assert!(textures.upload(&device, &queue, &[])?.is_empty());
    assert!(
        textures
            .upload(
                &device,
                &queue,
                &[
                    rgba_upload,
                    TextureUpload {
                        mips: &[],
                        ..rgba_upload
                    }
                ]
            )
            .is_err()
    );
    let mut uploads = vec![rgba_upload];
    if texture::supported(&adapter, &device, TextureFormat::Bc7Unorm) {
        uploads.push(bc_upload);
    }
    let handles = textures.upload(&device, &queue, &uploads)?;
    assert_eq!(handles.len(), uploads.len());
    let rgba = handles[0];
    let sampled = sample_tail(&device, &queue, &pipelines.textured, textures.get(rgba)?)?;
    assert_eq!(sampled, [40, 100, 220, 255]);
    println!("RGBA8 1x1 mip: {sampled:?}");
    textures.unload(rgba)?;
    assert!(textures.get(rgba).is_err());
    assert!(textures.unload(rgba).is_err());

    if let Some(&bc7) = handles.get(1) {
        let sampled = sample_tail(&device, &queue, &pipelines.textured, textures.get(bc7)?)?;
        assert_eq!(sampled, [255; 4]);
        println!("BC7 1x1 mip: {sampled:?}");
        textures.unload(bc7)?;
    } else {
        println!("BC7 unavailable on this adapter");
    }
    let replacement = textures.upload(&device, &queue, &[rgba_upload])?[0];
    assert!(textures.get(rgba).is_err());
    textures.unload(replacement)?;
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
