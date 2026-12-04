use super::*;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, Options, ResidentVisibilityInstances, VisibilityInstance,
    VisibilityMesh, VisibilityView,
};

mod coverage;
mod indexed_basis;
mod indexed_blend;
mod indexed_hdr;
mod material;

fn indexed_frame<'a>(
    view: VisibilityView,
    mesh: &'a VisibilityMesh,
    instances: &'a ResidentVisibilityInstances,
) -> Frame<'a> {
    Frame {
        clear: [0., 0., 0., 1.],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(VisibilityFrame::with_mesh(view, mesh, instances)),
    }
}

fn indexed_targets(
    extent: Extent,
    samples: AntiAliasing,
) -> Result<(WgpuOffscreen, WgpuOffscreen)> {
    let gpu = WgpuOffscreen::new_with_options(
        extent,
        Options {
            gpu_timing: true,
            validation: true,
            anti_aliasing: samples,
        },
    )?;
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TIMESTAMP_QUERY,
        required_limits: wgpu::Limits {
            max_storage_buffers_per_shader_stage: 0,
            ..wgpu::Limits::downlevel_defaults()
        },
        ..Default::default()
    }))?;
    let mut render = RenderDevice::with_shared_device(
        &adapter,
        &device,
        &queue,
        crate::offscreen::FORMAT,
        samples,
    )?;
    render.timing = Some(crate::timing::Timing::new(&device, &queue)?);
    let cpu = WgpuOffscreen::from_render(extent, render)?;
    assert_eq!(cpu.render.visibility_capacity(), 0);
    assert_eq!(gpu.anti_aliasing(), samples);
    assert_eq!(cpu.anti_aliasing(), samples);
    Ok((gpu, cpu))
}

#[test]
#[ignore = "requires a native wgpu GPU with indirect draw and compute timestamps"]
fn native_indexed_visibility_matches_cpu_and_resets_after_resource_changes() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 96,
        height: 64,
    };
    let (mut gpu, mut cpu) = indexed_targets(extent, AntiAliasing::Msaa4x)?;
    println!("Indexed visibility adapter {}", gpu.adapter_name());

    let positions = [
        [0., 0., 0., 0.],
        [-1., -1., 0., 1.],
        [1., -1., 0., 1.],
        [-1., 1., 0., 1.],
        [1., 1., 0., 0.5],
    ];
    let triangle = VisibilityMesh::new(positions.to_vec(), vec![1, 2, 3])?;
    let square = VisibilityMesh::new(positions.to_vec(), vec![1, 2, 3, 2, 4, 3])?;
    let candidate = |center_half_size, color| VisibilityInstance {
        center_half_size,
        color,
    };
    let mut candidates = vec![candidate([4., 0., 0.5, 0.25], [1.; 4]); 10_000];
    candidates[..3].copy_from_slice(&[
        candidate([-0.5, 0., 0.5, 0.25], [1., 0., 0., 1.]),
        candidate([0.5, 0., 0.75, 0.25], [0., 1., 0., 1.]),
        candidate([1.6, 0., 0.5, 0.25], [0., 0., 1., 1.]),
    ]);
    let instances = ResidentVisibilityInstances::new(candidates.clone())?;
    candidates[0].color = [0., 0., 1., 1.];
    let replacement = ResidentVisibilityInstances::new(candidates)?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let camera = |offset| {
        VisibilityView::new([
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [offset, 0., 0., 1.],
        ])
    };
    let view = camera(0.)?;
    let shifted = camera(-1.3)?;
    let base = indexed_frame(view, &triangle, &instances);
    for (frame, expected) in [
        (base, [0, 1]),
        (indexed_frame(shifted, &square, &instances), [1, 2]),
    ] {
        let batch = frame.visibility.unwrap();
        let mut ids = Vec::new();
        batch.view.select(batch.instances(), &mut ids);
        assert_eq!(ids, expected);
        assert_eq!(gpu.measure_visibility(batch, 0, 1)?.visible_ids, ids);
        assert!(gpu.timed_frame(frame)?.is_finite());
        assert!(cpu.timed_frame(frame)?.is_finite());
    }

    let compare = |gpu: &mut WgpuOffscreen, cpu: &mut WgpuOffscreen, frame| -> Result<_> {
        let pixels = gpu.draw_rgba8(frame)?;
        assert_eq!(cpu.draw_rgba8(frame)?, pixels);
        Ok(pixels)
    };
    let pixel = |pixels: &[u8], x, y| pixels.as_chunks::<4>().0[y * extent.width as usize + x];
    let blank = [0, 0, 0, 255];
    let original = compare(&mut gpu, &mut cpu, base)?;
    assert_eq!(pixel(&original, 16, 37), [255, 0, 0, 255]);
    assert_eq!(pixel(&original, 32, 26), blank);
    let filled = compare(&mut gpu, &mut cpu, indexed_frame(view, &square, &instances))?;
    assert!(pixel(&filled, 32, 26)[0] > 170);
    let moved = compare(
        &mut gpu,
        &mut cpu,
        indexed_frame(shifted, &square, &instances),
    )?;
    assert_eq!(pixel(&moved, 16, 37)[0], 0);
    assert!(moved.as_chunks::<4>().0.iter().any(|pixel| pixel[2] > 170));
    for frame in [
        indexed_frame(shifted, &triangle, &empty),
        indexed_frame(camera(20.)?, &square, &instances),
    ] {
        let pixels = compare(&mut gpu, &mut cpu, frame)?;
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == blank)
        );
    }
    let replaced = compare(
        &mut gpu,
        &mut cpu,
        indexed_frame(view, &triangle, &replacement),
    )?;
    assert_eq!(pixel(&replaced, 16, 37), [0, 0, 255, 255]);
    let legacy = Frame {
        visibility: Some(VisibilityFrame::new(view, &instances.as_slice()[..3])),
        ..base
    };
    let legacy = gpu.draw_rgba8(legacy)?;
    assert_ne!(legacy, original);
    assert_eq!(compare(&mut gpu, &mut cpu, base)?, original);
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu GPU with indirect draw and compute timestamps"]
fn native_visibility_matches_cpu_set_and_draw_and_resets_indirect_count() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut output = WgpuOffscreen::new_with_options(
        Extent {
            width: 96,
            height: 64,
        },
        Options {
            gpu_timing: true,
            validation: true,
            ..Default::default()
        },
    )?;
    println!("Visibility adapter {}", output.adapter_name());
    let view = VisibilityView::new([
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ])?;
    let cube = |center_half_size, color| VisibilityInstance {
        center_half_size,
        color,
    };
    let instances = [
        cube([-0.5, 0., 0.5, 0.25], [1., 0., 0., 1.]),
        cube([0.5, 0., 0.75, 0.25], [0., 1., 0., 1.]),
        cube([1.25, 0., 0.5, 0.25], [0., 1., 1., 1.]),
        cube([-1.26, 0., 0.5, 0.25], [0., 0., 1., 1.]),
        cube([0., 0., -0.5, 0.25], [1., 0., 1., 1.]),
        cube([0., 0., 1.5, 0.25], [1., 1., 0., 1.]),
    ];
    let batch = VisibilityFrame::new(view, &instances);
    let mut cpu_ids = Vec::new();
    view.select(batch.instances(), &mut cpu_ids);
    assert_eq!(cpu_ids, [0, 1, 2]);
    let measured = output.measure_visibility(batch, 1, 3)?;
    assert_eq!(measured.visible_ids, cpu_ids);
    assert!(
        measured
            .compute_ns
            .iter()
            .all(|ns| ns.is_finite() && *ns >= 0.0)
    );
    let perspective = VisibilityView::new([
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0.125, 0., -0.5, 0.25],
        [0., 0., 1., 1.],
    ])?;
    perspective.select(batch.instances(), &mut cpu_ids);
    assert_eq!(
        output
            .measure_visibility(VisibilityFrame::new(perspective, batch.instances()), 0, 1)?
            .visible_ids,
        cpu_ids,
    );

    let frame = Frame {
        clear: [0., 0., 0., 1.],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(batch),
    };
    let gpu = output.draw_rgba8(frame)?;
    let cpu = frame.with_cpu_visibility(|frame| output.draw_rgba8(frame))?;
    assert_eq!(gpu, cpu);
    assert!(output.timed_frame(frame)?.is_finite());
    assert!(gpu.as_chunks::<4>().0.iter().any(|pixel| pixel[0] > 220));
    let empty = Frame {
        visibility: Some(VisibilityFrame::new(view, &[])),
        ..frame
    };
    assert!(
        output
            .draw_rgba8(empty)?
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [0, 0, 0, 255])
    );
    assert_eq!(output.draw_rgba8(frame)?, gpu);
    Ok(())
}
