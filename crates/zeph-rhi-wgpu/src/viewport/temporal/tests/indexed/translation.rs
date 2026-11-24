use zeph_rhi::{
    BufferUpdate, ResidentVisibilityInstances, VisibilityInputs, VisibilityTranslationSource,
};

use super::{lod::check_visible, *};
use crate::visibility::IndexedCamera;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_indexed_translation_matches_dense_upload_and_preserves_history() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let mut fallback = None;
    for compute in [false, true] {
        let mut limits = wgpu::Limits::default();
        if !compute {
            limits.max_storage_buffers_per_shader_stage = 2;
        }
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_limits: limits,
                ..Default::default()
            }))?;
        if compute && crate::visibility::capacity(&adapter, &device) < 33 {
            println!(
                "{}: indirect visibility unavailable",
                adapter.get_info().name
            );
            break;
        }
        let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
        let images = verify_translation(&mut viewport, compute)?;
        if let Some(expected) = &fallback {
            assert!(
                expected == &images,
                "translated camera images or history differ"
            );
        } else {
            fallback = Some(images);
        }
        println!(
            "{} ({}) {}: translated positions, paused reuse, dense replacement and history verified",
            adapter.get_info().name,
            adapter.get_info().backend.to_str(),
            if compute { "indirect" } else { "direct" }
        );
    }
    Ok(())
}

fn verify_translation(viewport: &mut WgpuViewport, compute: bool) -> Result<[Vec<u8>; 3]> {
    let instance = |x, color| VisibilityInstance {
        center_half_size: [x, -0.0, 0.5, 0.18],
        color,
    };
    let mut values = vec![instance(5.0, [1.0; 4]); 33];
    values[0] = instance(-0.5, RED);
    values[1] = instance(0.0, [0.0, 1.0, 0.0, 1.0]);
    values[32] = instance(0.5, BLUE);
    let base = ResidentVisibilityInstances::new_moving(values.clone())?;
    let source =
        VisibilityTranslationSource::new(&base, (0..33).map(|slot| matches!(slot, 0 | 31 | 32)))?;
    let identity = source.translated([0.0; 3])?;
    let displaced = source.translated([0.125, 0.0, 0.0])?;
    let paused = source.translated([0.125, 0.0, 0.0])?;
    values[32].center_half_size[0] = 0.75;
    let dense = base.with_moved_instances(values)?;
    let inverse = VisibilityTranslationSource::new(&base, (0..33).map(|slot| slot == 1))?;
    let inverse = inverse.translated([0.125, 0.0, 0.0])?;
    let empty = ResidentVisibilityInstances::new_moving(Vec::new())?;
    let empty = VisibilityTranslationSource::new(&empty, [])?.translated([0.125, 0.0, 0.0])?;
    let mesh = VisibilityMesh::new(
        QUAD.map(|[x, y]| [x, y, 0.0, 1.0]).to_vec(),
        INDICES.to_vec(),
    )?;
    let view = VisibilityView::new(IDENTITY)?;
    let frame = |snapshot| indexed(VisibilityFrame::with_mesh(view, &mesh, snapshot), &[]);
    let render_update = |viewport: &mut WgpuViewport,
                         frame: Frame<'_>,
                         fill: Option<BufferUpdate>,
                         dense_update|
     -> Result<Vec<u8>> {
        let snapshot = frame.visibility.unwrap().resident_instances().unwrap();
        let report = viewport.draw_with_diagnostics(frame, 1)?;
        assert_eq!(report.gpu_visibility, compute);
        if compute {
            let inputs = viewport.render.visibility_inputs(frame).camera;
            if let Some(expected) = fill {
                assert!(
                    matches!(inputs, VisibilityInputs::TranslatedIndirect { source, .. } if source == expected)
                );
            } else {
                assert!(
                    matches!(inputs, VisibilityInputs::Indirect { instances, .. } if instances == dense_update)
                );
            }
            check_visible(viewport, if snapshot.is_empty() { 0 } else { 3 })?;
            if !snapshot.is_empty() {
                check_candidates(viewport, frame, snapshot.as_slice())?;
            }
        }
        display(viewport)
    };

    let before = render_update(
        viewport,
        frame(&identity),
        Some(BufferUpdate::Upload),
        BufferUpdate::None,
    )?;
    assert_eq!(pixel(&before, EXTENT, [16, 32]), [255, 0, 0, 255]);
    assert_eq!(pixel(&before, EXTENT, [48, 32]), [0, 0, 255, 255]);
    let moved = render_update(
        viewport,
        frame(&displaced),
        Some(BufferUpdate::Resident),
        BufferUpdate::None,
    )?;
    assert_ne!(before, moved);
    assert_eq!(pixel(&moved, EXTENT, [12, 32]), [255, 0, 0, 255]);
    assert_eq!(pixel(&moved, EXTENT, [44, 32]), [0, 0, 255, 255]);
    assert_eq!(
        render_update(viewport, frame(&paused), None, BufferUpdate::Resident)?,
        moved
    );
    let cleared = render_update(viewport, frame(&empty), None, BufferUpdate::None)?;
    assert!(
        cleared
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == BLACK)
    );
    assert_eq!(
        render_update(viewport, frame(&paused), None, BufferUpdate::Resident)?,
        moved
    );
    let replacement = render_update(viewport, frame(&dense), None, BufferUpdate::Upload)?;
    assert_eq!(pixel(&replacement, EXTENT, [56, 32]), [0, 0, 255, 255]);
    assert_eq!(
        render_update(
            viewport,
            frame(&displaced),
            Some(BufferUpdate::Resident),
            BufferUpdate::None
        )?,
        moved
    );
    if compute {
        let render = &mut viewport.render;
        render.prepare_offscreen(EXTENT, frame(&inverse))?;
        assert!(matches!(
            render.visibility_inputs(frame(&inverse)).camera,
            VisibilityInputs::TranslatedIndirect {
                source: BufferUpdate::Upload,
                ..
            }
        ));
        let mut abandoned = render.device.create_command_encoder(&Default::default());
        render.encode_visibility(&mut abandoned, frame(&inverse));
    }
    assert_ne!(
        render_update(
            viewport,
            frame(&inverse),
            Some(BufferUpdate::Resident),
            BufferUpdate::None
        )?,
        moved
    );

    assert_eq!(submit(viewport, frame(&identity), false)?.samples, 1);
    if compute {
        check_visible(viewport, 3)?;
    }
    assert_eq!(submit(viewport, frame(&identity), true)?.samples, 2);
    if compute {
        check_visible(viewport, 3)?;
    }
    assert_eq!(submit(viewport, frame(&displaced), true)?.samples, 3);
    if compute {
        check_visible(viewport, 3)?;
    }
    let state = viewport.temporal.as_ref().unwrap();
    let history = readback(viewport, &state.history[state.write ^ 1].color, 8)?;
    for x in [12, 36, 44] {
        let offset = ((32 * EXTENT.width + x) * 8 + 6) as usize;
        assert_eq!(
            u16::from_le_bytes(history[offset..offset + 2].try_into()?),
            0x4200
        );
    }
    let temporal = display(viewport)?;
    Ok([moved, temporal, history])
}

fn check_candidates(
    viewport: &WgpuViewport,
    frame: Frame<'_>,
    expected: &[VisibilityInstance],
) -> Result<()> {
    let render = &viewport.render;
    let IndexedCamera::Indirect { storage, .. } = render.indexed_geometry(frame).camera else {
        panic!("expected translated indirect candidates");
    };
    let bytes: &[u8] = bytemuck::cast_slice(expected);
    let staging = render.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Translated candidates readback"),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut commands = render.device.create_command_encoder(&Default::default());
    commands.copy_buffer_to_buffer(storage[0], 0, &staging, 0, bytes.len() as u64);
    let submission = render.queue.submit([commands.finish()]);
    let slice = staging.slice(..);
    let (sender, receiver) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    render.device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(5)),
    })?;
    receiver.try_recv()??;
    assert!(
        slice.get_mapped_range().as_ref() == bytes,
        "translated candidate bytes differ"
    );
    staging.unmap();
    Ok(())
}
