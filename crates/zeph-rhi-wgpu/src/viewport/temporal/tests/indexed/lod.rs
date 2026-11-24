use zeph_rhi::{ResidentVisibilityInstances, VisibilityLod};

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_indexed_lod_resets_only_switching_instance_history() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let feature = wgpu::Features::INDIRECT_FIRST_INSTANCE;
    let mut cpu_image = None;
    for features in [wgpu::Features::empty(), adapter.features() & feature] {
        if features.is_empty() && cpu_image.is_some() {
            break;
        }
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: features,
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            }))?;
        let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
        let gpu = features.contains(feature);
        let image = verify_lod_history(&mut viewport, gpu)?;
        if let Some(cpu) = &cpu_image {
            assert_eq!(cpu, &image);
        } else {
            cpu_image = Some(image);
        }
        println!(
            "{} ({}) {}: tier change discarded only the changed slot’s history",
            adapter.get_info().name,
            adapter.get_info().backend.to_str(),
            if gpu { "GPU" } else { "CPU" },
        );
    }
    Ok(())
}

fn verify_lod_history(viewport: &mut WgpuViewport, gpu: bool) -> Result<Vec<u8>> {
    let positions = QUAD.map(|[x, y]| [x, y, 0.0, 1.0]).to_vec();
    let base = VisibilityMesh::new(positions.clone(), INDICES.to_vec())?;
    let mesh = base.with_lods(
        vec![6],
        vec![VisibilityLod {
            mesh: VisibilityMesh::new(positions, vec![0, 1, 2])?,
            error: 0.09,
            draw_counts: vec![3],
        }],
    )?;
    let candidates = ResidentVisibilityInstances::new_moving(vec![
        VisibilityInstance {
            center_half_size: [-0.48, 0.0, 0.5, 0.4],
            color: RED,
        },
        VisibilityInstance {
            center_half_size: [0.52, 0.0, 0.5, 0.18],
            color: BLUE,
        },
    ])?;
    let frame = |clip| -> Result<_> {
        let view = VisibilityView::new(clip)?;
        Ok(indexed(
            VisibilityFrame::with_mesh(view, &mesh, &candidates).with_lod_extent(EXTENT),
            &[],
        ))
    };
    let before = frame(IDENTITY)?;
    let mut pulled_back = IDENTITY;
    pulled_back[0][0] = 0.65;
    pulled_back[1][1] = 0.65;
    let after = frame(pulled_back)?;
    let report = submit(viewport, before, true)?;
    assert_eq!(report.samples, 1);
    assert_eq!(report.diagnostics.unwrap().gpu_visibility, gpu);
    if gpu {
        check_visible(viewport, 2)?;
    }
    assert_eq!(submit(viewport, before, true)?.samples, 2);
    if gpu {
        check_visible(viewport, 2)?;
    }
    let report = submit(viewport, after, true)?;
    assert_eq!(report.samples, 3);
    assert_eq!(report.diagnostics.unwrap().gpu_visibility, gpu);
    if gpu {
        check_visible(viewport, 2)?;
    }
    let state = viewport.temporal.as_ref().unwrap();
    assert_eq!(
        state.prior_instance_poses,
        [
            if gpu {
                candidates.as_slice()[0].center_half_size
            } else {
                [0.0; 4]
            },
            candidates.as_slice()[1].center_half_size,
        ]
    );
    let history = readback(viewport, &state.history[state.write ^ 1].color, 8)?;
    for ([x, y], count) in [([25, 36], 0x3c00), ([45, 34], 0x4200)] {
        let offset = ((y * EXTENT.width + x) * 8 + 6) as usize;
        assert_eq!(
            u16::from_le_bytes(history[offset..offset + 2].try_into()?),
            count
        );
    }

    let image = display(viewport)?;
    assert_eq!(pixel(&image, EXTENT, [19, 27]), BLACK);
    assert_eq!(pixel(&image, EXTENT, [25, 36]), [255, 0, 0, 255]);

    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let view = VisibilityView::new(IDENTITY)?;
    for (residents, lod, count) in [
        (&candidates, false, 2),
        (&candidates, true, 2),
        (&empty, true, 0),
        (&candidates, true, 2),
    ] {
        let batch = VisibilityFrame::with_mesh(view, &mesh, residents);
        let batch = if lod {
            batch.with_lod_extent(EXTENT)
        } else {
            batch
        };
        let report = viewport.draw_with_diagnostics(indexed(batch, &[]), 4)?;
        assert_eq!(report.gpu_visibility, gpu || !lod);
        if report.gpu_visibility {
            check_visible(viewport, count)?;
        }
        assert_eq!(
            pixel(&display(viewport)?, EXTENT, [15, 37]) == BLACK,
            count == 0
        );
    }
    Ok(image)
}

pub(super) fn check_visible(viewport: &mut WgpuViewport, expected: u32) -> Result<()> {
    crate::viewport::tests::poll_until(std::time::Duration::from_secs(5), || {
        let Some(sample) = viewport.poll_gpu_diagnostics()? else {
            return Ok(false);
        };
        assert_eq!(sample.visible_instances, Some(expected));
        Ok(true)
    })
}
