use zeph_rhi::HdrMotion;

use super::*;

pub(super) const BACKGROUND: [u8; 4] = [18, 20, 26, 255];
pub(super) const REJECTED: [u8; 4] = [230, 36, 153, 255];
pub(super) const STATIONARY: [u8; 4] = [128, 128, 128, 255];
pub(super) const RIGHT: [u8; 4] = [255, 128, 128, 255];

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_hdr_motion_debug_reprojects_camera_without_accumulating() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
    let geometry = [
        world_quad([-0.92, -0.92, 0.92, 0.92], 0.2, BLUE),
        world_quad([-0.20, -0.20, 0.20, 0.20], 0.75, RED),
    ]
    .concat();
    let overlay = draw_quad([-0.2, -0.2, 0.2, 0.2], 0.8, [0.0, 1.0, 0.0, 1.0]);
    let draws = [Draw {
        first_vertex: 0,
        vertex_count: 6,
        texture: None,
        alpha: AlphaMode::Opaque,
    }];
    let mut frame = Frame {
        vertices: &overlay,
        draws: &draws,
        ..world(&geometry)
    };
    frame.lighting.as_mut().unwrap().uniforms.bloom = [0.25, 0.6, 0.0, 0.0];
    let center = [32, 32];
    let corner = [0, 0];
    let initial = render(&mut viewport, frame, None, true, false)?;
    assert_palette(&initial, center, REJECTED);
    assert_palette(&initial, corner, BACKGROUND);
    let stationary = render(&mut viewport, frame, None, true, true)?;
    assert_palette(&stationary, center, STATIONARY);
    for _ in 1..TEMPORAL_SAMPLES {
        assert_eq!(render(&mut viewport, frame, None, true, true)?, stationary);
    }

    let mut nudged = frame;
    let matrix = &mut nudged.lighting.as_mut().unwrap().uniforms.camera_matrix;
    matrix[3][0] = 0.0625;
    matrix[3][1] = -0.0625;
    let nudged_image = render(&mut viewport, nudged, None, true, true)?;
    assert_palette(&nudged_image, center, [223, 223, 128, 255]);

    assert_palette(
        &render(&mut viewport, frame, None, false, false)?,
        center,
        REJECTED,
    );
    let mut moved = frame;
    let matrix = &mut moved.lighting.as_mut().unwrap().uniforms.camera_matrix;
    matrix[2][0] = 0.75;
    matrix[2][1] = -0.5;
    let moved_image = render(&mut viewport, moved, None, true, true)?;
    assert_palette(&moved_image, center, REJECTED);
    assert_palette(&moved_image, [50, 44], [255, 255, 128, 255]);

    let motion = geometry
        .iter()
        .map(|vertex| {
            let [x, y, z] = vertex.position;
            MotionVertex {
                current_clip: [x, y, z, 1.0],
                previous_clip: [x, y, z, 1.0],
                history_valid: 1,
            }
        })
        .collect::<Vec<_>>();
    let stream = Some(HdrMotion {
        flat: &motion,
        materials: &[],
    });
    assert_palette(
        &render(&mut viewport, frame, stream, true, false)?,
        center,
        REJECTED,
    );
    assert_palette(
        &render(&mut viewport, frame, stream, true, true)?,
        center,
        STATIONARY,
    );
    assert_palette(
        &render(&mut viewport, frame, None, true, false)?,
        center,
        REJECTED,
    );
    assert_eq!(submit(&mut viewport, frame, true)?.samples, 1);
    assert_eq!(submit(&mut viewport, frame, true)?.samples, 2);
    assert_eq!(render(&mut viewport, frame, None, true, false)?, initial);
    Ok(())
}

pub(super) fn render(
    viewport: &mut WgpuViewport,
    frame: Frame<'_>,
    motion: Option<HdrMotion<'_>>,
    continuous: bool,
    history: bool,
) -> Result<Vec<u8>> {
    let report = viewport
        .draw_hdr_motion_debug_with_diagnostics(frame, motion, continuous, Some(1))?
        .unwrap();
    assert_eq!(report.samples > 1, history);
    let diagnostics = report.diagnostics.unwrap();
    assert!(!diagnostics.bloom_active);
    assert_eq!(diagnostics.blended_draw_calls, 0);
    let graph = diagnostics.graph.unwrap();
    let passes = graph.passes();
    let producer = &passes[passes.len() - 2];
    let indexed = frame
        .visibility
        .and_then(|visibility| visibility.resident_instances())
        .is_some_and(|instances| instances.has_motion_slots() || instances.has_camera_distances());
    assert_eq!(
        producer.name(),
        if indexed {
            "shade in linear HDR"
        } else if motion.is_some() {
            "raster HDR motion vectors"
        } else {
            "reproject HDR camera motion"
        }
    );
    let display_pass = passes.last().unwrap();
    assert_eq!(display_pass.name(), zeph_rhi::MOTION_DISPLAY_PASS);
    let [
        (vectors, zeph_rhi::Usage::Sampled),
        (_, zeph_rhi::Usage::Sampled),
    ] = display_pass.reads()
    else {
        panic!("HDR motion display samples motion and depth");
    };
    assert!(
        producer
            .writes()
            .contains(&(*vectors, zeph_rhi::Usage::ColorAttachment))
    );
    display(viewport)
}

pub(super) fn assert_palette(image: &[u8], point: [u32; 2], expected: [u8; 4]) {
    let actual = pixel(image, EXTENT, point);
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(actual, expected)| actual.abs_diff(expected) <= 1),
        "pixel {point:?} expected {expected:?}, got {actual:?}"
    );
}
