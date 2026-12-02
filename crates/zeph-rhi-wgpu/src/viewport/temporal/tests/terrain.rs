use zeph_rhi::{
    MAX_TERRAIN_PAINT_AXIS, ResidentVisibilityInstances, TerrainPaint, TerrainPaintUniforms,
    TextureFormat, TextureHandle, TextureUpload, VisibilityFrame, VisibilityInstance,
    VisibilityMesh, VisibilityView,
};

use super::*;

pub(super) fn solid_layer() -> TerrainPaintUniforms {
    TerrainPaintUniforms {
        origin_and_inverse_cell: [0.0, 0.0, 1.0, 0.0],
        size_and_layers: [2, 2, 1, 0],
        inverse_tile_sizes: [[1.0, 1.0, 0.0, 0.0]; 4],
        layer_colors: [[0.0; 4]; 4],
        weights: [[[1.0, 0.0, 0.0, 0.0]; MAX_TERRAIN_PAINT_AXIS]; MAX_TERRAIN_PAINT_AXIS],
    }
}

pub(super) fn texel(viewport: &mut WgpuViewport, color: [u8; 4]) -> Result<TextureHandle> {
    viewport.upload_texture(TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &[color.into()],
    })
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_standard_terrain_preserves_flat_tail_and_restarts_temporal_history() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
    let red = texel(&mut viewport, [255, 0, 0, 0])?;
    let blue = texel(&mut viewport, [0, 0, 255, 255])?;
    let black = [0.0, 0.0, 0.0, 1.0];
    let green = [0.0, 1.0, 0.0, 1.0];
    let mut geometry = Geometry::new(EXTENT);
    geometry.quad([0.0, 0.0, 32.0, 64.0], 0.5, black, [0.0; 2]);
    geometry.quad([32.0, 0.0, 64.0, 64.0], 0.5, green, [0.0; 2]);
    let draws = geometry.draws();
    let plain = geometry.frame(&draws);
    let uniforms = solid_layer();
    let paint = TerrainPaint {
        vertices: 6,
        uniforms: &uniforms,
        textures: [red; 4],
    };
    let painted = Frame {
        terrain: Some(paint),
        ..plain
    };
    let mut solid_vertices = geometry.vertices.clone();
    solid_vertices[..6]
        .iter_mut()
        .for_each(|vertex| vertex.color = RED);
    viewport.draw(Frame {
        vertices: &solid_vertices,
        ..plain
    })?;
    let expected = display(&viewport)?;
    viewport.draw(painted)?;
    assert_eq!(display(&viewport)?, expected);
    let sample = |viewport: &mut WgpuViewport, frame| -> Result<u8> {
        Ok(viewport
            .draw_temporal(frame, &geometry.motion, true, None)?
            .context("Standard terrain temporal output unavailable")?
            .samples)
    };
    assert_eq!(sample(&mut viewport, painted)?, 1);
    assert_eq!(display(&viewport)?, expected);
    assert_eq!(sample(&mut viewport, painted)?, 2);

    let mut tiled = uniforms;
    tiled.inverse_tile_sizes[0] = [2.0, 2.0, 0.0, 0.0];
    let rescaled = Frame {
        terrain: Some(TerrainPaint {
            uniforms: &tiled,
            ..paint
        }),
        ..plain
    };
    assert_eq!(sample(&mut viewport, rescaled)?, 1);
    assert_eq!(sample(&mut viewport, rescaled)?, 2);
    let replacement = Frame {
        terrain: Some(TerrainPaint {
            textures: [blue; 4],
            uniforms: &tiled,
            ..paint
        }),
        ..plain
    };
    assert_eq!(sample(&mut viewport, replacement)?, 1);
    let image = display(&viewport)?;
    assert_eq!(pixel(&image, EXTENT, [16, 32]), [0, 0, 255, 255]);
    assert_eq!(pixel(&image, EXTENT, [48, 32]), [0, 255, 0, 255]);
    assert_eq!(sample(&mut viewport, replacement)?, 2);
    assert_eq!(sample(&mut viewport, plain)?, 1);
    assert_eq!(
        pixel(&display(&viewport)?, EXTENT, [16, 32]),
        [0, 0, 0, 255]
    );
    viewport.draw(painted)?;
    viewport.unload_texture(red)?;
    assert!(viewport.draw(painted).is_err());
    viewport.draw(replacement)?;
    let mesh = VisibilityMesh::new(
        vec![
            [-1.0, -1.0, 0.0, 1.0],
            [1.0, -1.0, 0.0, 1.0],
            [1.0, 1.0, 0.0, 1.0],
            [-1.0, 1.0, 0.0, 1.0],
        ],
        vec![0, 1, 2, 0, 2, 3],
    )?;
    let instances = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [-0.5, 0.0, 0.75, 0.15],
        color: RED,
    }])?;
    let view = VisibilityView::new(glam::Mat4::IDENTITY.to_cols_array_2d())?;
    let visibility = VisibilityFrame::with_mesh(view, &mesh, &instances).with_stream_draws(&draws);
    viewport.draw(Frame {
        draws: &[],
        visibility: Some(visibility),
        ..replacement
    })?;
    let indexed = display(&viewport)?;
    assert_eq!(pixel(&indexed, EXTENT, [16, 32]), [255, 0, 0, 255]);
    assert_eq!(pixel(&indexed, EXTENT, [8, 32]), [0, 0, 255, 255]);
    assert_eq!(pixel(&indexed, EXTENT, [48, 32]), [0, 255, 0, 255]);
    println!(
        "{}: Standard paint prefix, solid tail, and history resets",
        adapter.get_info().name
    );
    Ok(())
}
