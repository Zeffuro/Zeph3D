use std::{cell::Cell, ops::Range, sync::mpsc, time::Duration};

use anyhow::{Context, Result, ensure};
use zeph_rhi::{LIGHTING_PASSES, LightingFrame, PresentedLightingTimings};

const MAX_TIMED_PASSES: usize = LIGHTING_PASSES + 1;
const INTERVAL_START: u32 = (MAX_TIMED_PASSES * 2) as u32;
const QUERY_COUNT: u32 = INTERVAL_START + 2;
const VIEWPORT_OFFSET: u64 = wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT;
const QUERY_BYTES: u64 = VIEWPORT_OFFSET + query_bytes(1);
const _: () = assert!(query_bytes(MAX_TIMED_PASSES) <= VIEWPORT_OFFSET);

pub(crate) struct Timing {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: Option<wgpu::Buffer>,
    ns_per_tick: f64,
    directional_reused: Cell<bool>,
    local_atlas_reused: Cell<bool>,
    hdr_screen_edges: Cell<bool>,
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
        let direct_map = device
            .features()
            .contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
        let resolve_access = if direct_map {
            wgpu::BufferUsages::MAP_READ
        } else {
            wgpu::BufferUsages::COPY_SRC
        };
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Showcase timestamp resolve"),
            size: QUERY_BYTES,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | resolve_access,
            mapped_at_creation: false,
        });
        let readback = (!direct_map).then(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Showcase timestamp readback"),
                size: QUERY_BYTES,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        });
        Ok(Self {
            queries,
            resolve,
            readback,
            ns_per_tick,
            directional_reused: Cell::new(false),
            local_atlas_reused: Cell::new(false),
            hdr_screen_edges: Cell::new(false),
        })
    }

    pub(crate) fn pass_writes(&self, pass_index: u32) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(pass_index * 2),
            end_of_pass_write_index: Some(pass_index * 2 + 1),
        }
    }

    pub(crate) fn pass_start(&self, pass_index: u32) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            end_of_pass_write_index: None,
            ..self.pass_writes(pass_index)
        }
    }

    pub(crate) fn pass_end(&self, pass_index: u32) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            beginning_of_pass_write_index: None,
            ..self.pass_writes(pass_index)
        }
    }

    pub(crate) fn compute_writes(&self, pass_index: u32) -> wgpu::ComputePassTimestampWrites<'_> {
        wgpu::ComputePassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(pass_index * 2),
            end_of_pass_write_index: Some(pass_index * 2 + 1),
        }
    }

    pub(crate) fn compute_start(&self, pass_index: u32) -> wgpu::ComputePassTimestampWrites<'_> {
        wgpu::ComputePassTimestampWrites {
            end_of_pass_write_index: None,
            ..self.compute_writes(pass_index)
        }
    }

    pub(crate) fn resolve<const N: usize>(&self, encoder: &mut wgpu::CommandEncoder) {
        self.resolve_passes(encoder, N);
    }

    pub(crate) fn begin_pass_interval(&self, encoder: &mut wgpu::CommandEncoder, pass_index: u32) {
        encoder.write_timestamp(&self.queries, pass_index * 2);
    }

    pub(crate) fn end_pass_interval(&self, encoder: &mut wgpu::CommandEncoder, pass_index: u32) {
        encoder.write_timestamp(&self.queries, pass_index * 2 + 1);
    }

    pub(crate) fn begin_interval(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.write_timestamp(&self.queries, INTERVAL_START);
    }

    pub(crate) fn end_interval(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.write_timestamp(&self.queries, INTERVAL_START + 1);
        self.resolve_queries(encoder, INTERVAL_START..QUERY_COUNT, 0);
    }

    fn resolve_passes(&self, encoder: &mut wgpu::CommandEncoder, passes: usize) {
        self.resolve_queries(encoder, 0..(passes * 2) as u32, 0);
    }

    fn resolve_queries(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queries: Range<u32>,
        offset: u64,
    ) {
        let bytes = queries.len() as u64 * u64::from(wgpu::QUERY_SIZE);
        encoder.resolve_query_set(&self.queries, queries, &self.resolve, offset);
        if let Some(readback) = &self.readback {
            encoder.copy_buffer_to_buffer(&self.resolve, offset, readback, offset, bytes);
        }
    }

    pub(crate) fn resolve_lighting(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        lighting: LightingFrame<'_>,
        gpu_visibility: bool,
    ) {
        let passes =
            self.lighting_visibility_index(lighting) as usize + usize::from(gpu_visibility);
        self.resolve_passes(encoder, passes);
    }

    pub(crate) fn resolve_lighting_frame(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        lighting: LightingFrame<'_>,
        gpu_visibility: bool,
        viewport: bool,
    ) {
        if viewport {
            encoder.write_timestamp(&self.queries, INTERVAL_START + 1);
            self.resolve_queries(encoder, INTERVAL_START..QUERY_COUNT, VIEWPORT_OFFSET);
        }
        self.resolve_lighting(encoder, lighting, gpu_visibility);
    }

    pub(crate) fn read_lighting_frame(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
        lighting: LightingFrame<'_>,
        gpu_visibility: bool,
        viewport: bool,
    ) -> Result<PresentedLightingTimings> {
        let indices = self.lighting_query_indices(lighting);
        let visibility = indices.into_iter().flatten().count();
        let pass_bytes = query_bytes(visibility + usize::from(gpu_visibility));
        let end = if viewport { QUERY_BYTES } else { pass_bytes };
        self.read_range(device, submission, 0..end, |bytes| {
            let durations = self.durations::<MAX_TIMED_PASSES>(&bytes[..pass_bytes as usize])?;
            let viewport_ns = viewport
                .then(|| {
                    self.durations::<1>(&bytes[VIEWPORT_OFFSET as usize..])
                        .map(|[ns]| ns)
                })
                .transpose()?;
            Ok(PresentedLightingTimings {
                surface_cpu: None,
                indexed_visibility: None,
                viewport_ns,
                lighting_pass_ns: indices.map(|index| index.map_or(0.0, |i| durations[i as usize])),
                lighting_pass_active: indices.map(|index| index.is_some()),
                visibility_compute_ns: gpu_visibility.then(|| durations[visibility]),
            })
        })
    }

    pub(crate) fn read_lighting(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
        lighting: LightingFrame<'_>,
        gpu_visibility: bool,
    ) -> Result<([f64; LIGHTING_PASSES], f64)> {
        let indices = self.lighting_query_indices(lighting);
        let visibility = indices.into_iter().flatten().count();
        let passes = visibility + usize::from(gpu_visibility);
        let durations = self.read_passes::<MAX_TIMED_PASSES>(device, submission, passes)?;
        Ok((
            indices.map(|index| index.map_or(0.0, |index| durations[index as usize])),
            durations[visibility],
        ))
    }

    pub(crate) fn set_shadow_reuse(&self, directional: bool, local: bool) {
        self.directional_reused.set(directional);
        self.local_atlas_reused.set(local);
    }

    pub(crate) fn set_hdr_screen_edges(&self, active: bool) {
        self.hdr_screen_edges.set(active);
    }

    pub(crate) fn lighting_visibility_index(&self, lighting: LightingFrame<'_>) -> u32 {
        self.lighting_query_indices(lighting)
            .into_iter()
            .flatten()
            .count() as u32
    }

    pub(crate) fn lighting_query_indices(
        &self,
        lighting: LightingFrame<'_>,
    ) -> [Option<u32>; LIGHTING_PASSES] {
        let active = [
            !self.directional_reused.get(),
            true,
            true,
            lighting.uses_bloom(),
            lighting.uses_ao() || self.hdr_screen_edges.get(),
            lighting.uses_local_shadows() && !self.local_atlas_reused.get(),
        ];
        let mut next = 0;
        active.map(|active| {
            active.then(|| {
                let index = next;
                next += 1;
                index
            })
        })
    }

    pub(crate) fn read<const N: usize>(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
    ) -> Result<[f64; N]> {
        self.read_passes(device, submission, N)
    }

    fn read_passes<const N: usize>(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
        passes: usize,
    ) -> Result<[f64; N]> {
        self.read_range(device, submission, 0..query_bytes(passes), |bytes| {
            self.durations(bytes)
        })
    }

    fn durations<const N: usize>(&self, bytes: &[u8]) -> Result<[f64; N]> {
        let mut durations = [0.0; N];
        let (pairs, _) = bytes.as_chunks::<{ size_of::<[u64; 2]>() }>();
        for (duration, pair) in durations.iter_mut().zip(pairs) {
            let [start, end]: [u64; 2] = bytemuck::pod_read_unaligned(pair);
            let ticks = end
                .checked_sub(start)
                .context("wgpu GPU timestamps went backwards")?;
            *duration = ticks as f64 * self.ns_per_tick;
        }
        Ok(durations)
    }

    fn read_range<T>(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
        range: Range<u64>,
        decode: impl FnOnce(&[u8]) -> Result<T>,
    ) -> Result<T> {
        zeph_profile::scope!("wgpu timestamp completion wait");
        let buffer = self.readback.as_ref().unwrap_or(&self.resolve);
        let slice = buffer.slice(range);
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
            decode(&mapped)
        })();
        buffer.unmap();
        result
    }
}

const fn query_bytes(passes: usize) -> u64 {
    (passes * 2 * wgpu::QUERY_SIZE as usize) as u64
}
