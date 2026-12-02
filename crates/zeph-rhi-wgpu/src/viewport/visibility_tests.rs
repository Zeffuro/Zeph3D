use std::time::Duration;

use anyhow::Result;
use zeph_rhi::{Extent, Frame, VisibilityFrame, VisibilityInstance, VisibilityView};

use super::{WgpuViewport, diagnostics, tests::poll_until};

#[test]
#[ignore = "requires native GPU frustum culling"]
fn viewport_samples_indirect_frustum_survivors_with_or_without_timestamps() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let view = VisibilityView::new(std::array::from_fn(|i| {
        std::array::from_fn(|j| f32::from(u8::from(i == j)))
    }))?;
    let candidates = [0.0, 0.5, 4.0].map(|x| VisibilityInstance {
        center_half_size: [x, 0.0, 0.5, 0.1],
        color: [1.0; 4],
    });
    let frame = |instances| Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(VisibilityFrame::new(view, instances)),
    };
    for timestamps in [false, true] {
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: if timestamps {
                    diagnostics::FEATURES
                } else {
                    wgpu::Features::empty()
                },
                ..Default::default()
            }))?;
        let mut viewport = WgpuViewport::new(
            &adapter,
            &device,
            &queue,
            Extent {
                width: 64,
                height: 48,
            },
        )?;
        let visible = frame(&candidates);
        let hidden = frame(&candidates[2..]);
        viewport.draw(visible)?;
        assert!(!viewport.diagnostics_pending());
        let report = viewport.draw_with_diagnostics(visible, 60)?;
        assert!(report.gpu_visibility && report.gpu_visibility_sampled);
        assert_eq!(report.visibility_candidates, Some(3));
        assert_eq!(report.gpu_sampled, timestamps);
        assert!(
            !viewport
                .draw_with_diagnostics(hidden, 61)?
                .gpu_visibility_sampled
        );
        poll_until(Duration::from_secs(5), || {
            let Some(sample) = viewport.poll_gpu_diagnostics()? else {
                return Ok(false);
            };
            assert_eq!(sample.id, 60);
            assert_eq!(sample.visible_instances, Some(2));
            assert_eq!(sample.elapsed_ns.is_some(), timestamps);
            println!("{} {sample:?}", adapter.get_info().backend.to_str());
            Ok(true)
        })?;
        assert!(
            viewport
                .draw_with_diagnostics(hidden, 62)?
                .gpu_visibility_sampled
        );
        poll_until(Duration::from_secs(5), || {
            let Some(sample) = viewport.poll_gpu_diagnostics()? else {
                return Ok(false);
            };
            assert_eq!(sample.id, 62);
            assert_eq!(sample.visible_instances, Some(0));
            Ok(true)
        })?;
        assert!(
            viewport
                .draw_with_diagnostics(visible, 63)?
                .gpu_visibility_sampled
        );
        viewport.cancel_diagnostics();
        poll_until(Duration::from_secs(5), || {
            assert!(viewport.poll_gpu_diagnostics()?.is_none());
            Ok(!viewport.diagnostics_pending())
        })?;
    }
    Ok(())
}
