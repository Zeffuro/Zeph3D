use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use zeph_rhi::{VISIBILITY_INDICES, VisibilityFrame};

use crate::{
    WgpuOffscreen, gpu_errors,
    render::RenderDevice,
    visibility::{Culler, DRAW_BYTES, MAX_PROBE_INSTANCES},
};

pub struct VisibilityMeasurement {
    pub visible_ids: Vec<u32>,
    pub compute_ns: Vec<f64>,
    pub completion_ns: Vec<f64>,
}

impl WgpuOffscreen {
    pub fn measure_visibility(
        &self,
        batch: VisibilityFrame<'_>,
        warmups: usize,
        samples: usize,
    ) -> Result<VisibilityMeasurement> {
        probe(&self.render, batch, warmups, samples)
    }
}

fn probe(
    render: &RenderDevice,
    batch: VisibilityFrame<'_>,
    warmups: usize,
    samples: usize,
) -> Result<VisibilityMeasurement> {
    ensure!(
        render.supports_visibility(),
        "GPU visibility is unavailable on {}",
        render.adapter_name
    );
    batch.validate_capacity(MAX_PROBE_INSTANCES)?;
    ensure!(
        samples > 0 && warmups.saturating_add(samples) <= 10_000,
        "invalid visibility measurement sample count"
    );
    let timing = render
        .timing
        .as_ref()
        .context("visibility measurement requires GPU timing")?;
    let count = batch.instances.len();
    let culler = gpu_errors(
        &render.device,
        "creating visibility probe resources",
        || Culler::new(&render.device, count.max(1)),
    )??;
    culler.write(&render.queue, batch);
    let mut compute_ns = Vec::with_capacity(samples);
    let mut completion_ns = Vec::with_capacity(samples);
    for pass in 0..warmups + samples {
        let start = Instant::now();
        let mut commands = render.device.create_command_encoder(&Default::default());
        culler.encode(&mut commands, count, Some(timing));
        timing.resolve::<1>(&mut commands);
        let submission = render.queue.submit([commands.finish()]);
        let [ns] = timing.read::<1>(&render.device, submission)?;
        let complete = start.elapsed().as_secs_f64() * 1_000_000_000.;
        if pass >= warmups {
            compute_ns.push(ns);
            completion_ns.push(complete);
        }
    }
    let visible_ids = read_visible_ids(render, &culler, count)?;
    Ok(VisibilityMeasurement {
        visible_ids,
        compute_ns,
        completion_ns,
    })
}

fn read_visible_ids(render: &RenderDevice, culler: &Culler, count: usize) -> Result<Vec<u32>> {
    let id_bytes = (count * size_of::<u32>()) as u64;
    let readback = render.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Visibility verification readback"),
        size: DRAW_BYTES + id_bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut commands = render.device.create_command_encoder(&Default::default());
    commands.copy_buffer_to_buffer(&culler.indirect, 0, &readback, 0, DRAW_BYTES);
    if count > 0 {
        commands.copy_buffer_to_buffer(&culler.visible, 0, &readback, DRAW_BYTES, id_bytes);
    }
    let submission = render.queue.submit([commands.finish()]);
    let slice = readback.slice(..);
    let (sender, receiver) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    let ids = (|| {
        render
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(5)),
            })
            .context("waiting for visibility readback")?;
        receiver
            .try_recv()
            .context("visibility map callback did not run")??;
        let bytes = slice.get_mapped_range();
        let (draw, ids) = bytes.split_at(DRAW_BYTES as usize);
        let [index_count, instances, first, base, start]: [u32; 5] =
            bytemuck::pod_read_unaligned(draw);
        ensure!(
            index_count as usize == VISIBILITY_INDICES.len()
                && instances as usize <= count
                && first == 0
                && base == 0
                && start == 0,
            "invalid GPU-generated indirect draw"
        );
        let mut visible: Vec<u32> = ids
            .as_chunks::<4>()
            .0
            .iter()
            .take(instances as usize)
            .map(|&bytes| u32::from_ne_bytes(bytes))
            .collect();
        visible.sort_unstable();
        Ok(visible)
    })();
    readback.unmap();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::{Extent, Frame, Options, VisibilityInstance, VisibilityView};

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
        let batch = VisibilityFrame {
            view,
            instances: &instances,
        };
        let mut cpu_ids = Vec::new();
        view.select(batch.instances, &mut cpu_ids);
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
        perspective.select(batch.instances, &mut cpu_ids);
        assert_eq!(
            output
                .measure_visibility(
                    VisibilityFrame {
                        view: perspective,
                        ..batch
                    },
                    0,
                    1
                )?
                .visible_ids,
            cpu_ids,
        );

        let frame = Frame {
            clear: [0., 0., 0., 1.],
            vertices: &[],
            draws: &[],
            lighting: None,
            visibility: Some(batch),
        };
        let gpu = output.draw_rgba8(frame)?;
        let cpu = frame.with_cpu_visibility(|frame| output.draw_rgba8(frame))?;
        assert_eq!(gpu, cpu);
        assert!(output.timed_frame(frame)?.is_finite());
        assert!(gpu.as_chunks::<4>().0.iter().any(|pixel| pixel[0] > 220));
        let empty = Frame {
            visibility: Some(VisibilityFrame {
                view,
                instances: &[],
            }),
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
}
