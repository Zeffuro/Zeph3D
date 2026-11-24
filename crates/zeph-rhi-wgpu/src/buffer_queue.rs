use std::{
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use zeph_rhi::{
    BufferCopy, BufferCopyBatch, BufferCopyRegion, BufferDesc, BufferDevice, BufferHandle,
    BufferRole, BufferSlots, BufferSubmission, BufferSubmissions,
};

use crate::{gpu_errors, new_instance, request_adapter};

const WAIT_TIMEOUT: Duration = Duration::from_secs(5);

pub struct WgpuBufferDevice {
    adapter_name: String,
    driver_info: Option<String>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    buffers: BufferSlots<wgpu::Buffer>,
    submissions: BufferSubmissions<PendingCopy>,
    device_lost: Arc<OnceLock<String>>,
    transfer_failed: bool,
}

struct PendingCopy {
    index: wgpu::SubmissionIndex,
    completed: Arc<AtomicBool>,
}

impl WgpuBufferDevice {
    pub fn new(validation: bool) -> Result<Self> {
        let instance = new_instance(
            wgpu::InstanceDescriptor::new_without_display_handle(),
            validation,
        )?;
        let adapter = request_adapter(&instance, None)
            .context("requesting a headless wgpu buffer adapter")?;
        let info = adapter.get_info();
        let adapter_name = format!("{} ({})", info.name, info.backend.to_str());
        let driver = format!("{} {}", info.driver, info.driver_info);
        let driver = driver.trim();
        let driver_info = (!driver.is_empty()).then(|| driver.to_owned());
        let defaults = wgpu::Limits::downlevel_defaults();
        let required_limits = wgpu::Limits {
            max_buffer_size: defaults
                .max_buffer_size
                .min(adapter.limits().max_buffer_size),
            ..defaults
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Zeph3D wgpu buffer device"),
            required_limits,
            ..Default::default()
        }))
        .with_context(|| format!("requesting wgpu buffer device for {adapter_name}"))?;

        let device_lost = Arc::new(OnceLock::new());
        let lost = device_lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            let _ = lost.set(format!("{reason:?}: {message}"));
        });
        Ok(Self {
            adapter_name,
            driver_info,
            device,
            queue,
            buffers: BufferSlots::default(),
            submissions: BufferSubmissions::default(),
            device_lost,
            transfer_failed: false,
        })
    }

    fn check_device(&self) -> Result<()> {
        if let Some(reason) = self.device_lost.get() {
            bail!("wgpu buffer device lost: {reason}");
        }
        ensure!(
            !self.transfer_failed,
            "wgpu buffer queue is unavailable after a failed transfer"
        );
        Ok(())
    }

    fn finish_transfer<T>(&mut self, result: Result<T>) -> Result<()> {
        // A failed native write or copy may have changed an initialized buffer.
        self.transfer_failed |= result.is_err();
        result?;
        self.check_device()
    }

    fn with_mapped(
        &self,
        buffer: &wgpu::Buffer,
        mode: wgpu::MapMode,
        range: Range<usize>,
        apply: impl FnOnce(wgpu::BufferSlice<'_>, Range<usize>),
    ) -> Result<()> {
        // A four-byte copy offset can fall inside an eight-byte map alignment unit.
        let aligned_start = range.start as u64 / wgpu::MAP_ALIGNMENT * wgpu::MAP_ALIGNMENT;
        let relative = range.start - aligned_start as usize..range.end - aligned_start as usize;
        let slice = buffer.slice(aligned_start..range.end as u64);
        let (sender, receiver) = mpsc::channel();
        let result = (|| {
            gpu_errors(&self.device, "requesting wgpu buffer mapping", || {
                slice.map_async(mode, move |result| {
                    let _ = sender.send(result);
                });
            })?;
            self.device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(WAIT_TIMEOUT),
                })
                .context("waiting for wgpu buffer mapping")?;
            receiver
                .try_recv()
                .context("wgpu buffer map callback did not run")?
                .context("mapping wgpu transfer buffer")?;
            apply(slice, relative);
            Ok::<_, anyhow::Error>(())
        })();
        // Reset the public map state even when the native mapping failed or is still pending.
        let unmap = gpu_errors(&self.device, "unmapping wgpu transfer buffer", || {
            buffer.unmap();
        });
        result.and(unmap)
    }

    fn write_validated(
        &mut self,
        handle: BufferHandle,
        range: Range<usize>,
        bytes: &[u8],
    ) -> Result<()> {
        let buffer = self.buffers.get(handle)?;
        let written = self.with_mapped(buffer, wgpu::MapMode::Write, range.clone(), |slice, at| {
            slice
                .get_mapped_range_mut()
                .slice(at)
                .copy_from_slice(bytes);
        });
        self.finish_transfer(written)?;
        self.buffers.mark_range_written(handle, range);
        Ok(())
    }

    fn submit_native(&self, batch: BufferCopyBatch<'_>) -> Result<wgpu::SubmissionIndex> {
        gpu_errors(&self.device, "submitting wgpu buffer copies", || {
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("Buffer copy commands"),
                });
            for copy in self.buffers.copy_regions(batch) {
                let copy = copy?;
                let source = self.buffers.get(copy.source)?;
                let destination = self.buffers.get(copy.destination)?;
                encoder.copy_buffer_to_buffer(
                    source,
                    copy.source_offset as u64,
                    destination,
                    copy.destination_offset as u64,
                    Some(copy.size as u64),
                );
            }
            Ok::<_, anyhow::Error>(self.queue.submit([encoder.finish()]))
        })?
    }

    fn wait_native(&mut self, submission: Result<wgpu::SubmissionIndex>) -> Result<()> {
        let completion = submission.and_then(|index| {
            self.device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(index),
                    timeout: Some(WAIT_TIMEOUT),
                })
                .context("waiting for wgpu buffer copies")
        });
        self.finish_transfer(completion)
    }

    fn submit_batch(&mut self, batch: BufferCopyBatch<'_>) -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        self.check_device()?;
        self.buffers
            .validate_batch_after(batch, self.submissions.pending_copies())?;
        let submission = self.submit_native(batch);
        self.wait_native(submission)?;
        if let Some(previous) = self.submissions.last_pending() {
            self.submissions
                .retire_through(previous, &mut self.buffers, drop);
        }
        self.buffers.mark_batch_copied(batch);
        Ok(())
    }

    fn read_validated(&self, buffer: &wgpu::Buffer, range: Range<usize>) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(range.len())
            .context("allocating wgpu buffer readback")?;
        self.with_mapped(buffer, wgpu::MapMode::Read, range, |slice, at| {
            bytes.extend_from_slice(&slice.get_mapped_range()[at]);
        })?;
        self.check_device()?;
        Ok(bytes)
    }
}

impl BufferDevice for WgpuBufferDevice {
    fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    fn driver_info(&self) -> Option<&str> {
        self.driver_info.as_deref()
    }

    fn create_buffer(&mut self, desc: BufferDesc) -> Result<BufferHandle> {
        desc.validate()?;
        self.check_device()?;
        let size = desc.size as u64;
        let limit = self.device.limits().max_buffer_size;
        ensure!(
            size <= limit,
            "wgpu buffer size {size} exceeds the device limit of {limit}"
        );
        let (label, usage) = match desc.role {
            BufferRole::Upload => (
                "Buffer upload",
                wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
            ),
            BufferRole::Device => (
                "Device buffer",
                wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            ),
            BufferRole::Readback => (
                "Buffer readback",
                wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            ),
        };
        let buffer = gpu_errors(&self.device, "creating wgpu transfer buffer", || {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        })?;
        Ok(self.buffers.insert(desc, buffer))
    }

    fn write_upload(&mut self, handle: BufferHandle, bytes: &[u8]) -> Result<()> {
        self.check_device()?;
        self.submissions.check_idle(handle)?;
        self.buffers.validate_write(handle, bytes)?;
        self.write_validated(handle, 0..bytes.len(), bytes)
    }

    fn write_upload_range(
        &mut self,
        handle: BufferHandle,
        offset: usize,
        bytes: &[u8],
    ) -> Result<()> {
        self.check_device()?;
        self.submissions.check_idle(handle)?;
        let range = self.buffers.validate_write_range(handle, offset, bytes)?;
        self.write_validated(handle, range, bytes)
    }

    fn submit_copies(&mut self, copies: &[BufferCopy]) -> Result<()> {
        self.submit_batch(BufferCopyBatch::Whole(copies))
    }

    fn submit_copy_regions(&mut self, copies: &[BufferCopyRegion]) -> Result<()> {
        self.submit_batch(BufferCopyBatch::Regions(copies))
    }

    fn enqueue_copies(&mut self, batch: BufferCopyBatch<'_>) -> Result<BufferSubmission> {
        self.check_device()?;
        ensure!(
            !batch.is_empty(),
            "cannot enqueue an empty buffer copy batch"
        );
        self.submissions.reserve()?;
        self.buffers
            .validate_batch_after(batch, self.submissions.pending_copies())?;
        let copies = self
            .buffers
            .copy_regions(batch)
            .collect::<Result<Vec<_>>>()?;
        let index = self.submit_native(BufferCopyBatch::Regions(&copies));
        self.transfer_failed |= index.is_err();
        let index = index?;
        let completed = Arc::new(AtomicBool::new(false));
        let callback = completed.clone();
        self.queue
            .on_submitted_work_done(move || callback.store(true, Ordering::Release));
        let ticket = self
            .submissions
            .push(PendingCopy { index, completed }, copies);
        self.check_device()?;
        Ok(ticket)
    }

    fn poll_submission(&mut self, submission: BufferSubmission) -> Result<bool> {
        self.check_device()?;
        let Some(pending) = self.submissions.native(submission)? else {
            return Ok(true);
        };
        let completion = self
            .device
            .poll(wgpu::PollType::Poll)
            .context("polling wgpu buffer copies");
        let completed = pending.completed.load(Ordering::Acquire);
        self.finish_transfer(completion)?;
        if completed {
            self.submissions
                .retire_through(submission, &mut self.buffers, drop);
        }
        Ok(completed)
    }

    fn wait_submission(&mut self, submission: BufferSubmission) -> Result<()> {
        self.check_device()?;
        if let Some(pending) = self.submissions.native(submission)? {
            self.wait_native(Ok(pending.index.clone()))?;
            self.submissions
                .retire_through(submission, &mut self.buffers, drop);
        }
        Ok(())
    }

    fn read_buffer(&mut self, handle: BufferHandle) -> Result<Vec<u8>> {
        self.check_device()?;
        self.submissions.check_idle(handle)?;
        let buffer = self.buffers.readable(handle)?;
        self.read_validated(buffer, 0..buffer.size() as usize)
    }

    fn read_buffer_range(
        &mut self,
        handle: BufferHandle,
        offset: usize,
        size: usize,
    ) -> Result<Vec<u8>> {
        self.check_device()?;
        self.submissions.check_idle(handle)?;
        let buffer = self.buffers.readable_range(handle, offset, size)?;
        self.read_validated(buffer, offset..offset + size)
    }

    fn destroy_buffer(&mut self, handle: BufferHandle) -> Result<()> {
        self.submissions.check_idle(handle)?;
        self.buffers.remove(handle).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a native wgpu adapter"]
    fn native_upload_failure_disables_transfers_after_validation_recovery() -> Result<()> {
        let _gpu = crate::NATIVE_GPU_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut device = WgpuBufferDevice::new(true)?;
        assert!(
            device
                .create_buffer(BufferDesc {
                    size: 2,
                    role: BufferRole::Upload,
                })
                .is_err()
        );
        let upload = device.create_buffer(BufferDesc {
            size: 4,
            role: BufferRole::Upload,
        })?;
        let destination = device.create_buffer(BufferDesc {
            size: 4,
            role: BufferRole::Device,
        })?;

        assert!(device.write_upload(upload, &[1, 2]).is_err());
        device.write_upload(upload, &[1, 2, 3, 4])?;
        device.buffers.get(upload)?.destroy();

        let error = device.write_upload(upload, &[5, 6, 7, 8]).unwrap_err();
        assert!(
            error.to_string().contains("wgpu buffer mapping"),
            "{error:#}"
        );
        let error = device
            .submit_copies(&[BufferCopy {
                source: upload,
                destination,
            }])
            .unwrap_err();
        assert!(
            error.to_string().contains("after a failed transfer"),
            "{error:#}"
        );
        device.destroy_buffer(upload)?;
        device.destroy_buffer(destination)?;
        Ok(())
    }
}
