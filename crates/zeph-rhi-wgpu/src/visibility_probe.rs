use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use zeph_rhi::VisibilityFrame;

use crate::{
    WgpuOffscreen, gpu_errors,
    render::RenderDevice,
    visibility::{Culler, DRAW_BYTES, index_count},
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
        render.visibility_capacity() > 0,
        "GPU visibility is unavailable on {}",
        render.adapter_name
    );
    batch.validate_capacity(render.visibility_capacity())?;
    ensure!(
        samples > 0 && warmups.saturating_add(samples) <= 10_000,
        "invalid visibility measurement sample count"
    );
    let timing = render
        .timing
        .as_ref()
        .context("visibility measurement requires GPU timing")?;
    let count = batch.instance_count();
    let mut culler = gpu_errors(
        &render.device,
        "creating visibility probe resources",
        || Culler::new(&render.device, count.max(1)),
    )??;
    culler.write(&render.device, &render.queue, batch, false, None)?;
    let mut compute_ns = Vec::with_capacity(samples);
    let mut completion_ns = Vec::with_capacity(samples);
    for pass in 0..warmups + samples {
        let start = Instant::now();
        let mut commands = render.device.create_command_encoder(&Default::default());
        culler.encode(&mut commands, count, 0, Some(timing.compute_writes(0)));
        timing.resolve::<1>(&mut commands);
        let submission = render.queue.submit([commands.finish()]);
        let [ns] = timing.read::<1>(&render.device, submission)?;
        let complete = start.elapsed().as_secs_f64() * 1_000_000_000.;
        if pass >= warmups {
            compute_ns.push(ns);
            completion_ns.push(complete);
        }
    }
    let visible_ids = read_visible_ids(render, &culler, count, index_count(batch))?;
    Ok(VisibilityMeasurement {
        visible_ids,
        compute_ns,
        completion_ns,
    })
}

fn read_visible_ids(
    render: &RenderDevice,
    culler: &Culler,
    count: usize,
    expected_index_count: usize,
) -> Result<Vec<u32>> {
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
            index_count as usize == expected_index_count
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
mod tests;
