use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;
use zeph_rhi::{
    Extent, MaterialDecalFrame, MaterialDecalTiles, MaterialDecalUniform, TextureSlots,
};

use super::{DecalResponse, Inputs, Result, decal_history};
use crate::viewport::{
    WgpuViewport,
    temporal::{Settings, tests::readback},
};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_decal_response_masks_only_crossed_texels() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let extent = Extent {
        width: 64,
        height: 2,
    };
    let viewport = WgpuViewport::new(&adapter, &device, &queue, extent)?;
    let size = wgpu::Extent3d {
        width: extent.width,
        height: extent.height,
        depth_or_array_layers: 1,
    };
    let make = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Decal response test input"),
            size,
            dimension: wgpu::TextureDimension::D2,
            mip_level_count: 1,
            sample_count: 1,
            format,
            usage,
            view_formats: &[],
        })
    };
    let motion = make(
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let row = std::array::from_fn::<_, 64, _>(|x| {
        [
            if x == 16 { 0 } else { 0x4800_u16 },
            0,
            0x3800,
            if x < 8 || x == 20 { 0xbc00 } else { 0x3c00 },
        ]
    });
    queue.write_texture(
        motion.as_image_copy(),
        bytemuck::cast_slice(&[row; 2]),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(64 * 8),
            rows_per_image: None,
        },
        size,
    );
    let motion = motion.create_view(&Default::default());
    let depth = std::array::from_fn::<_, 2, _>(|_| {
        make(
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&Default::default())
    });
    let mut initialize = device.create_command_encoder(&Default::default());
    for view in &depth {
        let _pass = initialize.begin_render_pass(&wgpu::RenderPassDescriptor {
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.5),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
    }
    queue.submit([initialize.finish()]);
    let settings = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Decal response test settings"),
        contents: bytemuck::bytes_of(&Settings {
            jitter: [0.4, 0.22, -0.4, -0.23],
            extent: [64.0, 2.0],
            history_enabled: 1,
            stationary: 0,
            sample_limit: 8,
            padding: [0; 3],
        }),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let history = decal_history::DecalHistory::new(&device)?;
    let mut projectors = MaterialDecalUniform::zeroed();
    projectors.count_and_grid[0] = 1;
    projectors.projectors[0].local_from_world = (Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0))
        * Mat4::from_translation(Vec3::new(-1.0 / 64.0, 0.0, 0.0)))
    .to_cols_array_2d();
    let color_atlas = TextureSlots::default().insert(());
    let frame = MaterialDecalFrame {
        color_atlas,
        data_atlas: color_atlas,
        projectors: &projectors,
        tiles: &MaterialDecalTiles::zeroed(),
        grid_extent: extent,
    };
    let response = DecalResponse::new(
        &device,
        &Inputs {
            source: &motion,
            motion: &motion,
            depth: depth.each_ref(),
            color: [&motion; 2],
            settings: &settings,
            material_decals: true,
            decal_response: true,
        },
        &history,
    )?;
    for zero in [false, true] {
        history.write(&queue, [Mat4::IDENTITY; 2], frame, false, zero);
        let mut encoder = device.create_command_encoder(&Default::default());
        response.encode(&mut encoder, 0);
        queue.submit([encoder.finish()]);
        let mask = readback(&viewport, &response.output, 1)?;
        let (rows, remainder) = mask.as_chunks::<64>();
        assert!(remainder.is_empty());
        for row in rows {
            for (x, &value) in row.iter().enumerate() {
                let crossed = ((17..24).contains(&x) || (49..57).contains(&x)) && x != 20;
                if crossed && !zero {
                    assert!((229..=230).contains(&value), "x{x}: {value}");
                } else {
                    assert_eq!(value, 0, "x{x}");
                }
            }
        }
    }
    Ok(())
}
