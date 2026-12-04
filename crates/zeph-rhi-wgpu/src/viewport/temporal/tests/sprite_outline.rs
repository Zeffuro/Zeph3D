use zeph_rhi::{
    DrawTexture, ResidentVisibilityInstances, SPRITE_OUTLINE, TextureFormat, TextureHandle,
    TextureUpload, VisibilityFrame, VisibilityInstance, VisibilityMesh, VisibilityView,
};

use super::*;

const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
const UV: [[f32; 2]; 6] = [
    [0.0, 0.0],
    [1.0, 0.0],
    [0.0, 1.0],
    [1.0, 0.0],
    [1.0, 1.0],
    [0.0, 1.0],
];

fn atlas(viewport: &mut WgpuViewport) -> Result<TextureHandle> {
    let pixels = (0..8)
        .flat_map(|y| {
            (0..16).flat_map(move |x| {
                let opaque = x >= 8 || ((2..6).contains(&x) && (2..6).contains(&y));
                [255, 0, 255, if opaque { 255 } else { 0 }]
            })
        })
        .collect();
    viewport.upload_texture(TextureUpload {
        extent: Extent {
            width: 16,
            height: 8,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &[pixels],
    })
}

fn geometry(shift: f32) -> Geometry {
    let mut scene = Geometry::new(EXTENT);
    scene.quad([0.0, 0.0, 64.0, 64.0], 0.3, BLUE, [0.0; 2]);
    scene.quad([16.0, 20.0, 23.0, 26.0], 0.8, RED, [0.0; 2]);
    scene.quad(
        [4.0 + shift, 8.0, 52.0 + shift, 56.0],
        0.6,
        GREEN,
        [shift, 0.0],
    );
    for (vertex, uv) in scene.vertices[12..].iter_mut().zip(UV) {
        vertex.uv = uv;
        vertex.normal_roughness = [2.0, 0.0, 0.0, SPRITE_OUTLINE];
        vertex.view_metallic = [0.0, 0.0, 0.5, 1.0];
    }
    scene.quad(
        [12.0 + shift, 16.0, 44.0 + shift, 48.0],
        0.6,
        [1.0; 4],
        [shift, 0.0],
    );
    for (vertex, [u, v]) in scene.vertices[18..].iter_mut().zip(UV) {
        vertex.uv = [u * 0.5, v];
    }
    scene
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_standard_indexed_atlas_outline_accumulates_and_tracks_motion() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
    let image = atlas(&mut viewport)?;
    let view = VisibilityView::new(glam::Mat4::IDENTITY.to_cols_array_2d())?;
    let mesh = VisibilityMesh::new(
        vec![
            [-1.0, -1.0, 0.0, 1.0],
            [1.0, -1.0, 0.0, 1.0],
            [1.0, 1.0, 0.0, 1.0],
            [-1.0, 1.0, 0.0, 1.0],
        ],
        vec![0, 1, 2, 0, 2, 3],
    )?;
    let residents = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [-0.86, 0.8, 0.8, 0.08],
        color: RED,
    }])?;
    let draws = [
        Draw {
            first_vertex: 0,
            vertex_count: 12,
            texture: None,
            alpha: AlphaMode::Opaque,
        },
        // The contour and Sprite body share the same draw in the presenter.
        Draw {
            first_vertex: 12,
            vertex_count: 12,
            texture: Some(DrawTexture::AtlasSprite(image)),
            alpha: AlphaMode::Opaque,
        },
    ];
    let visibility = VisibilityFrame::with_mesh(view, &mesh, &residents).with_stream_draws(&draws);
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(visibility),
    };
    let sample = |viewport: &mut WgpuViewport, scene: &Geometry, continuous| -> Result<u8> {
        Ok(viewport
            .draw_temporal(
                Frame {
                    vertices: &scene.vertices,
                    ..frame
                },
                &scene.motion,
                continuous,
                None,
            )?
            .context("missing indexed atlas outline temporal output")?
            .samples)
    };
    let history = |viewport: &WgpuViewport| {
        let temporal = viewport.temporal.as_ref().unwrap();
        readback(viewport, &temporal.history[temporal.write ^ 1].color, 8)
    };
    let count = |bytes: &[u8], x: usize, y: usize| {
        let offset = (y * EXTENT.width as usize + x) * 8 + 6;
        u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
    };
    let still = geometry(0.0);
    viewport.draw(Frame {
        vertices: &still.vertices,
        ..frame
    })?;
    let spatial = display(&viewport)?;
    assert_eq!(sample(&mut viewport, &still, false)?, 1);
    assert_eq!(display(&viewport)?, spatial);
    for samples in 2..=TEMPORAL_SAMPLES {
        assert_eq!(sample(&mut viewport, &still, true)?, samples);
    }
    let settled = display(&viewport)?;
    assert_eq!(pixel(&settled, EXTENT, [17, 30]), [0, 255, 0, 255]);
    assert_eq!(pixel(&settled, EXTENT, [17, 24]), [255, 0, 0, 255]);
    assert_eq!(pixel(&settled, EXTENT, [27, 30]), [255, 0, 255, 255]);
    assert_eq!(pixel(&settled, EXTENT, [44, 30]), [0, 0, 255, 255]);
    assert_eq!(count(&history(&viewport)?, 17, 30), 0x4800);
    assert_eq!(
        sample(&mut viewport, &geometry(8.0), true)?,
        TEMPORAL_SAMPLES
    );
    let moved = history(&viewport)?;
    assert_eq!(count(&moved, 25, 30), 0x4800);
    assert_eq!(count(&moved, 17, 30), 0x3c00);
    let settled = display(&viewport)?;
    assert_eq!(pixel(&settled, EXTENT, [25, 30]), [0, 255, 0, 255]);
    assert_eq!(pixel(&settled, EXTENT, [17, 30]), [0, 0, 255, 255]);
    println!(
        "{}: atlas contour coverage, occlusion and moved history",
        adapter.get_info().name
    );
    Ok(())
}
