use zeph_rhi::{AntiAliasing, Options, TemporalInput};

use super::*;
use crate::WgpuOffscreen;

#[test]
#[ignore = "requires a native wgpu adapter with encoder timestamps"]
fn standalone_temporal_captures_refine_and_reset_after_fallback() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut output = WgpuOffscreen::new_with_options(
        EXTENT,
        Options {
            anti_aliasing: AntiAliasing::Taa,
            gpu_timing: true,
            validation: true,
        },
    )?;
    let mut geometry = Geometry::new(EXTENT);
    let points = [[4.25, 4.375], [58.75, 4.375], [4.25, 58.9375]];
    geometry.extend(points, 0.5, RED, [0.0; 2]);
    let draws = geometry.draws();
    let frame = geometry.frame(&draws);
    let input = Some(TemporalInput::Clip(&geometry.motion));
    let ordinary = output.draw_rgba8(frame)?;
    let (first, samples) = output.draw_with_temporal(frame, input, true, true)?;
    assert_eq!(samples, Some(1));
    assert_eq!(first.as_ref(), Some(&ordinary));
    for next in 2..TEMPORAL_SAMPLES {
        let (pixels, samples) = output.draw_with_temporal(frame, input, true, false)?;
        assert!(pixels.is_none());
        assert_eq!(samples, Some(next));
    }
    let (settled, samples) = output.draw_with_temporal(frame, input, true, true)?;
    assert_eq!(samples, Some(TEMPORAL_SAMPLES));
    assert_eq!(output.anti_aliasing(), AntiAliasing::Taa);
    assert_edge_improvement(
        &ordinary,
        &settled.context("missing settled readback")?,
        points,
    );
    let (time, samples) = output.timed_frame_with_temporal(frame, input, true)?;
    assert!(time.is_finite() && time > 0.0);
    assert_eq!(samples, Some(TEMPORAL_SAMPLES));

    let (fallback, samples) = output.draw_with_temporal(frame, None, true, true)?;
    assert_eq!(samples, None);
    assert_eq!(output.anti_aliasing(), AntiAliasing::Off);
    assert_eq!(fallback.as_ref(), Some(&ordinary));
    let (fresh, samples) = output.draw_with_temporal(frame, input, true, true)?;
    assert_eq!(samples, Some(1));
    assert_eq!(fresh.as_ref(), Some(&ordinary));
    println!(
        "{}: refined offscreen output, timed {time:.0} ns, reset after fallback",
        output.adapter_name()
    );
    Ok(())
}
