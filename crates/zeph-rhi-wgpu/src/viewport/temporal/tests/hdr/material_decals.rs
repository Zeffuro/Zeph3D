use zeph_rhi::{MaterialDecalFrame, MaterialDecalTiles, MaterialDecalUniform, MotionVertex};

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_material_decals_reset_only_crossed_receiver_history() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
    let upload = |viewport: &mut WgpuViewport, format, pixel| {
        viewport.upload_texture(TextureUpload {
            extent: Extent {
                width: 1,
                height: 1,
            },
            format,
            mips: &[Vec::from(pixel)],
        })
    };
    let color_atlas = upload(
        &mut viewport,
        TextureFormat::Rgba8Srgb,
        [235u8, 32, 19, 255],
    )?;
    let data_atlas = upload(
        &mut viewport,
        TextureFormat::Rgba8Unorm,
        [241u8, 128, 176, 255],
    )?;
    let mut projectors = MaterialDecalUniform::zeroed();
    projectors.count_and_grid = [1, 5, 2, 2];
    projectors.projectors[0].local_from_world =
        Mat4::from_scale(glam::vec3(2.0, 2.0, 1.0)).to_cols_array_2d();
    projectors.projectors[0].direction = [0.0, 0.0, 1.0, 0.0];
    projectors.projectors[0].weights = [1.0; 4];
    projectors.projectors[0].color = [0, 1, 1, 1];
    projectors.projectors[0].normal = [1, 1, 1, 1];
    projectors.rects[..2].fill([0, 0, 1, 1]);
    let mut tiles = MaterialDecalTiles::zeroed();
    tiles.masks[0][..2].fill(0x0001_0001);
    let decals = MaterialDecalFrame {
        color_atlas,
        data_atlas,
        projectors: &projectors,
        tiles: &tiles,
        grid_extent: EXTENT,
    };
    let old = world_quad([-0.9, -0.9, 0.9, 0.9], 0.5, [0.1, 0.55, 0.14, 1.0]);
    let moved = old.map(|mut vertex| {
        vertex.position[0] += 0.125;
        vertex
    });
    for (vertices, expected) in [(&old, 1), (&moved, 2)] {
        let mut frame = world(vertices);
        frame.lighting.as_mut().unwrap().material_decals = Some(decals);
        let flat = std::array::from_fn::<_, 6, _>(|i| {
            let [x, y, z] = vertices[i].position;
            let [old_x, old_y, old_z] = old[i].position;
            MotionVertex {
                current_clip: [x, y, z, 1.0],
                previous_clip: [old_x, old_y, old_z, 1.0],
                history_valid: 1,
            }
        });
        let report = viewport
            .draw_temporal_hdr_motion(
                frame,
                HdrMotion {
                    flat: &flat,
                    materials: &[],
                },
                expected != 1,
                Some(1),
            )?
            .context("HDR temporal velocity was unavailable")?;
        assert_eq!(report.samples, expected);
    }

    let history = color_history(&viewport)?;
    for (x, expected) in [
        (12, 0x4000),
        (16, 0x3c00),
        (32, 0x4000),
        (48, 0x3c00),
        (54, 0x4000),
    ] {
        assert_eq!(
            history_pixel(&history, [x, 32])[3],
            expected,
            "history length at x{x}"
        );
    }
    Ok(())
}
