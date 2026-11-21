use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result, ensure};

pub(super) const LIGHTING_PASSES: usize = 3;
const QUERY_COUNT: u32 = (LIGHTING_PASSES * 2) as u32;
const QUERY_BYTES: u64 = query_bytes::<LIGHTING_PASSES>();

pub(crate) struct Timing {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    ns_per_tick: f64,
}

impl Timing {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self> {
        let ns_per_tick = f64::from(queue.get_timestamp_period());
        ensure!(
            ns_per_tick.is_finite() && ns_per_tick > 0.0,
            "wgpu returned an invalid GPU timestamp period"
        );
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("Showcase timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: QUERY_COUNT,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Showcase timestamp resolve"),
            size: QUERY_BYTES,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Showcase timestamp readback"),
            size: QUERY_BYTES,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Ok(Self {
            queries,
            resolve,
            readback,
            ns_per_tick,
        })
    }

    pub(crate) fn pass_writes(&self, pass_index: u32) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(pass_index * 2),
            end_of_pass_write_index: Some(pass_index * 2 + 1),
        }
    }

    pub(crate) fn compute_writes(&self, pass_index: u32) -> wgpu::ComputePassTimestampWrites<'_> {
        wgpu::ComputePassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(pass_index * 2),
            end_of_pass_write_index: Some(pass_index * 2 + 1),
        }
    }

    pub(crate) fn resolve<const N: usize>(&self, encoder: &mut wgpu::CommandEncoder) {
        let count = (N * 2) as u32;
        encoder.resolve_query_set(&self.queries, 0..count, &self.resolve, 0);
        encoder.copy_buffer_to_buffer(&self.resolve, 0, &self.readback, 0, query_bytes::<N>());
    }

    pub(crate) fn read<const N: usize>(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
    ) -> Result<[f64; N]> {
        zeph_profile::scope!("wgpu timestamp completion wait");
        let slice = self.readback.slice(..query_bytes::<N>());
        let (sender, receiver) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let result = (|| {
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(5)),
                })
                .context("waiting for wgpu GPU timestamps")?;
            receiver
                .try_recv()
                .context("wgpu GPU timestamp map callback did not run")?
                .context("mapping wgpu GPU timestamps")?;
            let mapped = slice.get_mapped_range();
            let mut durations = [0.0; N];
            let (pairs, _) = mapped.as_chunks::<{ size_of::<[u64; 2]>() }>();
            for (duration, pair) in durations.iter_mut().zip(pairs) {
                let [start, end]: [u64; 2] = bytemuck::pod_read_unaligned(pair);
                let ticks = end
                    .checked_sub(start)
                    .context("wgpu GPU timestamps went backwards")?;
                *duration = ticks as f64 * self.ns_per_tick;
            }
            Ok(durations)
        })();
        self.readback.unmap();
        result
    }
}

const fn query_bytes<const N: usize>() -> u64 {
    (N * 2 * wgpu::QUERY_SIZE as usize) as u64
}
