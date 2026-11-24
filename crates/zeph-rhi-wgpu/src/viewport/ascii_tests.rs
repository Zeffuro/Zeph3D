use anyhow::Result;
use zeph_rhi::{AlphaMode, Draw, Extent, Frame, Vertex, ascii};

use super::{WgpuViewport, temporal::tests::display};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn live_glyphs_match_cell_colors_and_crop_on_resize() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let info = device.adapter_info();
    println!("{} ({})", info.name, info.backend.to_str());

    let initial = Extent {
        width: 16,
        height: 20,
    };
    let resized = Extent {
        width: 19,
        height: 23,
    };
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, initial)?;
    let vertices = [
        [-1., 1.],
        [0., 1.],
        [0., 0.],
        [-1., 1.],
        [0., 0.],
        [-1., 0.],
    ]
    .map(|[x, y]| Vertex {
        clip_position: [x, y, 0.5, 1.0],
        color: [0., 1., 0., 1.],
        ..Default::default()
    });
    let frame = Frame {
        clear: [1.0; 4],
        vertices: &vertices,
        material_details: &[],
        material_uvs: &[],
        draws: &[Draw {
            first_vertex: 0,
            vertex_count: 6,
            texture: None,
            alpha: AlphaMode::Opaque,
        }],
        lighting: None,
        visibility: None,
    };
    viewport.draw(frame)?;
    let ordinary = display(&viewport)?;
    viewport.set_ascii(true)?;
    assert!(viewport.draw_temporal(frame, &[], true, None)?.is_none());
    for (sample, extent) in [initial, resized].into_iter().enumerate() {
        assert_eq!(viewport.resize(extent)?, sample != 0);
        let grid = ascii::grid(extent);
        let mut cells = WgpuViewport::new(&adapter, &device, &queue, grid)?;
        cells.draw(frame)?;
        let source = display(&cells)?;
        assert_eq!(&source[..4], &[0, 255, 0, 255]);
        assert_eq!(&source[source.len() - 4..], &[255; 4]);
        let report = viewport.draw_with_diagnostics(frame, sample as u64)?;
        assert!(report.ascii_glyphs);
        assert_eq!(report.draw_calls, 2);
        assert_eq!(report.vertices, Some(9));
        let graph = report.graph.unwrap();
        let glyphs = graph.passes().last().unwrap();
        assert_eq!(glyphs.name(), "ASCII glyph resolve");
        assert_eq!(
            glyphs.writes(),
            &[(graph.output(), zeph_rhi::Usage::ColorAttachment)]
        );
        assert!(glyphs.reads().iter().any(|&(resource, usage)| {
            usage == zeph_rhi::Usage::Sampled
                && graph.resource(resource).unwrap().name() == "ASCII cell color"
        }));
        let image = display(&viewport)?;
        assert_eq!(image.len(), (extent.width * extent.height * 4) as usize);
        for (index, rgba) in image.as_chunks::<4>().0.iter().enumerate() {
            let x = index as u32 % extent.width;
            let y = index as u32 / extent.width;
            let cell = ((y / ascii::CELL_HEIGHT) * grid.width + x / ascii::CELL_WIDTH) as usize;
            let (glyph, ink) = match &source[cell * 4..cell * 4 + 4] {
                [0, 255, 0, 255] => (6, [51, 255, 51, 255]),
                [255, 255, 255, 255] => (9, [255; 4]),
                other => panic!("unexpected source color {other:?}"),
            };
            let (column, row) = (x % ascii::CELL_WIDTH, y % ascii::CELL_HEIGHT);
            let covered = (1..=5).contains(&column)
                && (1..=7).contains(&row)
                && ascii::GLYPHS[glyph][row as usize - 1] & (1 << (5 - column)) != 0;
            assert_eq!(
                *rgba,
                if covered { ink } else { ascii::BACKGROUND },
                "pixel {x},{y}"
            );
        }
    }
    viewport.set_ascii(false)?;
    viewport.resize(initial)?;
    let restored = viewport.draw_with_diagnostics(frame, 2)?;
    assert!(!restored.ascii_glyphs);
    assert_eq!(
        restored.graph.unwrap().passes().last().unwrap().name(),
        "draw"
    );
    assert_eq!(display(&viewport)?, ordinary);
    Ok(())
}
