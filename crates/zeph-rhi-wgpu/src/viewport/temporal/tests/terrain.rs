use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, MAX_TERRAIN_PAINT_AXIS, ResidentVisibilityInstances,
    TerrainPaint, TerrainPaintUniforms, TextureFormat, TextureHandle, TextureUpload,
    VisibilityFrame, VisibilityInstance, VisibilityMesh, VisibilityView,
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
    let indexed_paint = Frame {
        draws: &[],
        visibility: Some(visibility),
        ..replacement
    };
    viewport.draw(indexed_paint)?;
    let indexed = display(&viewport)?;
    assert_eq!(pixel(&indexed, EXTENT, [16, 32]), [255, 0, 0, 255]);
    assert_eq!(pixel(&indexed, EXTENT, [8, 32]), [0, 0, 255, 255]);
    assert_eq!(pixel(&indexed, EXTENT, [48, 32]), [0, 255, 0, 255]);
    verify_late_layers(&mut viewport, &geometry, indexed_paint)?;
    verify_streamed_cutout(&mut viewport, &geometry, indexed_paint)?;
    println!(
        "{}: Standard paint prefix, solid tail, and history resets",
        adapter.get_info().name
    );
    Ok(())
}

fn verify_streamed_cutout(
    viewport: &mut WgpuViewport,
    ground: &Geometry,
    painted: Frame<'_>,
) -> Result<()> {
    let rows = [255, 0, 255, 255, 255, 0, 255, 0].to_vec();
    let split = viewport.upload_texture(TextureUpload {
        extent: Extent {
            width: 2,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &[rows],
    })?;
    let opaque = texel(viewport, [255, 255, 255, 255])?;
    let draws = [
        painted.stream_draws()[0],
        Draw {
            first_vertex: 12,
            vertex_count: 6,
            texture: Some(DrawTexture::Sprite(split)),
            alpha: AlphaMode::Opaque,
        },
        Draw {
            first_vertex: 18,
            vertex_count: 6,
            texture: Some(DrawTexture::Sprite(opaque)),
            alpha: AlphaMode::Blend,
        },
        Draw {
            first_vertex: 24,
            vertex_count: 6,
            texture: Some(DrawTexture::ScreenOverlay(None)),
            alpha: AlphaMode::Opaque,
        },
    ];
    let geometry = |shift| {
        let mut scene = Geometry::new(EXTENT);
        scene.vertices.extend_from_slice(&ground.vertices);
        scene.motion.extend_from_slice(&ground.motion);
        scene.quad(
            [6.0 + shift, 12.0, 38.0 + shift, 52.0],
            0.7,
            [1.0; 4],
            [shift, 0.0],
        );
        let uv = [
            [0.0, 0.0],
            [1.0, 0.0],
            [0.0, 1.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
        ];
        for (vertex, uv) in scene.vertices[12..].iter_mut().zip(uv) {
            vertex.uv = uv;
        }
        scene.quad([6.0, 28.0, 30.0, 38.0], 0.6, [1.0, 1.0, 0.0, 1.0], [0.0; 2]);
        scene.quad([10.0, 2.0, 14.0, 6.0], 0.5, RED, [0.0; 2]);
        scene
    };
    let frame = |vertices, layers| Frame {
        vertices,
        visibility: Some(painted.visibility.unwrap().with_stream_draws(layers)),
        ..painted
    };
    let sample = |viewport: &mut WgpuViewport, frame, motion, continuous| -> Result<u8> {
        Ok(viewport
            .draw_temporal(frame, motion, continuous, None)?
            .context("Standard indexed cutout temporal unavailable")?
            .samples)
    };
    let history = |viewport: &WgpuViewport| {
        let state = viewport.temporal.as_ref().unwrap();
        readback(viewport, &state.history[state.write ^ 1].color, 8)
    };
    let channel = |bytes: &[u8], [x, y]: [u32; 2], channel: u32| {
        let first = ((y * EXTENT.width + x) * 8 + channel * 2) as usize;
        u16::from_le_bytes(bytes[first..first + 2].try_into().unwrap())
    };

    let still = geometry(0.0);
    for samples in 1..=TEMPORAL_SAMPLES {
        let base = frame(&still.vertices[..18], &draws[..2]);
        assert_eq!(
            sample(viewport, base, &still.motion[..18], samples > 1)?,
            samples
        );
    }
    let opaque_history = history(viewport)?;
    assert_eq!(channel(&opaque_history, [8, 22], 3), 0x4800);
    let pixels = display(viewport)?;
    assert_eq!(pixel(&pixels, EXTENT, [8, 32]), [255, 0, 255, 255]);
    assert_eq!(pixel(&pixels, EXTENT, [16, 32]), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, EXTENT, [26, 32]), [0, 0, 255, 255]);

    for samples in 1..=TEMPORAL_SAMPLES {
        let layered = frame(&still.vertices, &draws);
        assert_eq!(
            sample(viewport, layered, &still.motion, samples > 1)?,
            samples
        );
    }
    assert_eq!(history(viewport)?, opaque_history);
    let pixels = display(viewport)?;
    assert_eq!(pixel(&pixels, EXTENT, [8, 32]), [255, 0, 255, 255]);
    assert_eq!(pixel(&pixels, EXTENT, [16, 32]), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, EXTENT, [26, 32]), [255, 255, 0, 255]);
    assert_eq!(pixel(&pixels, EXTENT, [11, 4]), [255, 0, 0, 255]);

    let moved = geometry(8.0);
    assert_eq!(
        sample(
            viewport,
            frame(&moved.vertices, &draws),
            &moved.motion,
            true
        )?,
        TEMPORAL_SAMPLES
    );
    let moved_history = history(viewport)?;
    // The newly covered texel only retains samples if it follows the Sprite into its old footprint.
    assert_eq!(channel(&moved_history, [27, 22], 3), 0x4800);
    assert_eq!(channel(&moved_history, [8, 22], 3), 0x3c00);
    assert_eq!(
        pixel(&display(viewport)?, EXTENT, [8, 22]),
        [0, 0, 255, 255]
    );

    let mut atlas_draws = draws;
    atlas_draws[1].texture = Some(DrawTexture::AtlasSprite(opaque));
    assert_eq!(
        sample(
            viewport,
            frame(&moved.vertices, &atlas_draws),
            &moved.motion,
            true
        )?,
        1
    );
    assert_eq!(
        pixel(&display(viewport)?, EXTENT, [27, 22]),
        [255, 255, 255, 255]
    );
    assert_eq!(sample(viewport, painted, &ground.motion, true)?, 1);
    assert_eq!(
        pixel(&display(viewport)?, EXTENT, [27, 22]),
        [0, 0, 255, 255]
    );
    println!("Streamed Sprite preserved cutout depth, eight samples, motion and layer isolation");
    Ok(())
}

fn verify_late_layers(
    viewport: &mut WgpuViewport,
    geometry: &Geometry,
    painted: Frame<'_>,
) -> Result<()> {
    let history = |viewport: &WgpuViewport| {
        let temporal = viewport.temporal.as_ref().unwrap();
        readback(viewport, &temporal.history[temporal.write ^ 1].color, 8)
    };
    for samples in 1..=zeph_rhi::TEMPORAL_SAMPLES {
        let capture = viewport.draw_temporal(painted, &geometry.motion, samples > 1, None)?;
        assert_eq!(capture.context("mixed terrain passes")?.samples, samples);
    }
    let background = history(viewport)?;
    let white = texel(viewport, [255; 4])?;
    let mut layered = Geometry::new(EXTENT);
    layered.vertices.extend_from_slice(&geometry.vertices);
    layered.motion.extend_from_slice(&geometry.motion);
    layered.quad([8.0, 12.0, 28.0, 52.0], 0.6, [1.0, 1.0, 0.0, 1.0], [0.0; 2]);
    layered.quad(
        [12.0, 28.0, 15.0, 36.0],
        0.1,
        [1.0, 0.0, 1.0, 1.0],
        [0.0; 2],
    );
    layered.quad(
        [12.0, 28.0, 15.0, 36.0],
        0.05,
        [0.0, 1.0, 0.0, 1.0],
        [0.0; 2],
    );
    let stream = [
        Draw {
            first_vertex: 0,
            vertex_count: 12,
            texture: None,
            alpha: AlphaMode::Opaque,
        },
        Draw {
            first_vertex: 12,
            vertex_count: 6,
            texture: Some(DrawTexture::Sprite(white)),
            alpha: AlphaMode::Blend,
        },
        Draw {
            first_vertex: 18,
            vertex_count: 6,
            texture: Some(DrawTexture::ScreenOverlay(None)),
            alpha: AlphaMode::Opaque,
        },
        Draw {
            first_vertex: 24,
            vertex_count: 6,
            texture: Some(DrawTexture::ScreenOverlay(Some(white))),
            alpha: AlphaMode::Opaque,
        },
    ];
    let composed = Frame {
        vertices: &layered.vertices,
        visibility: Some(painted.visibility.unwrap().with_stream_draws(&stream)),
        ..painted
    };
    for samples in 1..=zeph_rhi::TEMPORAL_SAMPLES {
        let capture = viewport.draw_temporal(composed, &layered.motion, samples > 1, None)?;
        assert_eq!(
            capture.context("mixed decal and HUD passes")?.samples,
            samples
        );
    }
    assert_eq!(history(viewport)?, background);
    let pixels = display(viewport)?;
    assert_eq!(pixel(&pixels, EXTENT, [13, 30]), [255, 0, 255, 255]);
    assert_eq!(pixel(&pixels, EXTENT, [16, 32]), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, EXTENT, [24, 32]), [255, 255, 0, 255]);
    Ok(())
}
