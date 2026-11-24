mod submission;

use std::{collections::HashMap, ops::Range};

use anyhow::{Context, Result, ensure};

use crate::slots::{SlotKey, Slots};
pub use submission::{BufferSubmission, BufferSubmissions};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BufferRole {
    Upload,
    Device,
    Readback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BufferDesc {
    pub size: usize,
    pub role: BufferRole,
}

impl BufferDesc {
    pub const MAX_SIZE: usize = 64 * 1024 * 1024;

    pub fn validate(self) -> Result<()> {
        ensure!(
            self.size != 0 && self.size <= Self::MAX_SIZE && self.size.is_multiple_of(4),
            "buffer size must be a positive multiple of four bytes up to 64 MiB"
        );
        Ok(())
    }
}

/// A device-owned buffer identity.
///
/// ```compile_fail
/// fn unpack(handle: zeph_rhi::BufferHandle) { let zeph_rhi::BufferHandle(_) = handle; }
/// ```
///
/// ```compile_fail
/// fn convert(texture: zeph_rhi::TextureHandle) -> zeph_rhi::BufferHandle { texture }
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BufferHandle(SlotKey);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BufferCopy {
    pub source: BufferHandle,
    pub destination: BufferHandle,
}

/// Byte offsets and length must be multiples of four, with nonzero length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BufferCopyRegion {
    pub source: BufferHandle,
    pub source_offset: usize,
    pub destination: BufferHandle,
    pub destination_offset: usize,
    pub size: usize,
}

#[derive(Clone, Copy)]
pub enum BufferCopyBatch<'a> {
    Whole(&'a [BufferCopy]),
    Regions(&'a [BufferCopyRegion]),
}

impl BufferCopyBatch<'_> {
    fn len(self) -> usize {
        match self {
            Self::Whole(copies) => copies.len(),
            Self::Regions(copies) => copies.len(),
        }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
}

pub trait BufferDevice {
    fn adapter_name(&self) -> &str;
    fn driver_info(&self) -> Option<&str> {
        None
    }

    fn create_buffer(&mut self, desc: BufferDesc) -> Result<BufferHandle>;
    fn write_upload(&mut self, handle: BufferHandle, bytes: &[u8]) -> Result<()>;
    fn write_upload_range(
        &mut self,
        handle: BufferHandle,
        offset: usize,
        bytes: &[u8],
    ) -> Result<()>;

    /// Validates the entire batch before submission and waits for ordered copies to complete.
    fn submit_copies(&mut self, copies: &[BufferCopy]) -> Result<()>;
    fn submit_copy_regions(&mut self, copies: &[BufferCopyRegion]) -> Result<()>;

    /// Queues a nonempty batch. Up to eight batches may be unretired at a time.
    fn enqueue_copies(&mut self, batch: BufferCopyBatch<'_>) -> Result<BufferSubmission>;

    /// Observes completion without waiting and retires all copies through this ticket.
    fn poll_submission(&mut self, submission: BufferSubmission) -> Result<bool>;
    fn wait_submission(&mut self, submission: BufferSubmission) -> Result<()>;

    fn read_buffer(&mut self, handle: BufferHandle) -> Result<Vec<u8>>;
    fn read_buffer_range(
        &mut self,
        handle: BufferHandle,
        offset: usize,
        size: usize,
    ) -> Result<Vec<u8>>;
    fn destroy_buffer(&mut self, handle: BufferHandle) -> Result<()>;
}

struct Buffer<T> {
    desc: BufferDesc,
    value: T,
    initialized: Initialized,
}

#[derive(Default)]
enum Initialized {
    #[default]
    Empty,
    Partial(Vec<Range<usize>>),
    Full,
}

impl Initialized {
    fn extend(&mut self, range: Range<usize>, size: usize) {
        if matches!(self, Self::Full) || range == (0..size) {
            *self = Self::Full;
            return;
        }
        let Self::Partial(ranges) = self else {
            *self = Self::Partial(vec![range]);
            return;
        };
        let first = ranges.partition_point(|entry| entry.end < range.start);
        let last = first + ranges[first..].partition_point(|entry| entry.start <= range.end);
        if first == last {
            ranges.insert(first, range);
            return;
        }
        let merged = range.start.min(ranges[first].start)..range.end.max(ranges[last - 1].end);
        if merged == (0..size) {
            *self = Self::Full;
        } else {
            ranges[first] = merged;
            ranges.drain(first + 1..last);
        }
    }

    fn end_at(&self, start: usize) -> usize {
        match self {
            Self::Empty => start,
            Self::Full => usize::MAX,
            Self::Partial(ranges) => {
                let index = ranges.partition_point(|entry| entry.end <= start);
                ranges
                    .get(index)
                    .filter(|entry| entry.start <= start)
                    .map_or(start, |entry| entry.end)
            }
        }
    }

    fn covers(&self, range: Range<usize>, pending: Option<&Self>) -> bool {
        let mut start = range.start;
        while start < range.end {
            let end = self
                .end_at(start)
                .max(pending.map_or(start, |pending| pending.end_at(start)));
            if end == start {
                return false;
            }
            start = end;
        }
        true
    }
}

fn checked_range(offset: usize, size: usize, capacity: usize) -> Result<Range<usize>> {
    ensure!(
        size != 0 && size.is_multiple_of(4) && offset.is_multiple_of(4),
        "buffer range requires an aligned offset and positive aligned size in four-byte units"
    );
    let end = offset.checked_add(size).context("buffer range overflow")?;
    ensure!(end <= capacity, "buffer range exceeds capacity");
    Ok(offset..end)
}

/// Shared validation and resource identity for backend implementations.
pub struct BufferSlots<T>(Slots<Buffer<T>>);

impl<T> Default for BufferSlots<T> {
    fn default() -> Self {
        Self(Slots::default())
    }
}

impl<T> BufferSlots<T> {
    pub fn insert(&mut self, desc: BufferDesc, value: T) -> BufferHandle {
        BufferHandle(self.0.insert(Buffer {
            desc,
            value,
            initialized: Initialized::Empty,
        }))
    }

    fn buffer(&self, handle: BufferHandle) -> Result<&Buffer<T>> {
        self.0.get(handle.0).context("invalid buffer handle")
    }

    pub fn get(&self, handle: BufferHandle) -> Result<&T> {
        Ok(&self.buffer(handle)?.value)
    }

    pub fn remove(&mut self, handle: BufferHandle) -> Result<T> {
        Ok(self
            .0
            .remove(handle.0)
            .context("invalid buffer handle")?
            .value)
    }

    pub fn validate_write(&self, handle: BufferHandle, bytes: &[u8]) -> Result<()> {
        let buffer = self.upload(handle)?;
        ensure!(
            bytes.len() == buffer.desc.size,
            "write must initialize the entire upload buffer"
        );
        Ok(())
    }

    pub fn validate_write_range(
        &self,
        handle: BufferHandle,
        offset: usize,
        bytes: &[u8],
    ) -> Result<Range<usize>> {
        checked_range(offset, bytes.len(), self.upload(handle)?.desc.size)
    }

    fn upload(&self, handle: BufferHandle) -> Result<&Buffer<T>> {
        let buffer = self.buffer(handle)?;
        ensure!(
            buffer.desc.role == BufferRole::Upload,
            "write requires an upload buffer"
        );
        Ok(buffer)
    }

    pub fn validate_copies(&self, copies: &[BufferCopy]) -> Result<()> {
        self.validate_batch(BufferCopyBatch::Whole(copies))
    }

    pub fn copy_regions<'a>(
        &'a self,
        batch: BufferCopyBatch<'a>,
    ) -> impl Iterator<Item = Result<BufferCopyRegion>> + 'a {
        (0..batch.len()).map(move |index| match batch {
            BufferCopyBatch::Regions(copies) => Ok(copies[index]),
            BufferCopyBatch::Whole(copies) => {
                let copy = copies[index];
                let size = self.buffer(copy.source)?.desc.size;
                ensure!(
                    size == self.buffer(copy.destination)?.desc.size,
                    "copy requires equally sized buffers"
                );
                Ok(BufferCopyRegion {
                    source: copy.source,
                    source_offset: 0,
                    destination: copy.destination,
                    destination_offset: 0,
                    size,
                })
            }
        })
    }

    pub fn validate_batch(&self, batch: BufferCopyBatch<'_>) -> Result<()> {
        self.validate_batch_after(batch, std::iter::empty())
    }

    pub fn validate_batch_after(
        &self,
        batch: BufferCopyBatch<'_>,
        pending: impl Iterator<Item = BufferCopyRegion>,
    ) -> Result<()> {
        let mut writes: HashMap<_, Initialized> = HashMap::new();
        for copy in pending {
            let destination = self.buffer(copy.destination)?;
            if !matches!(destination.initialized, Initialized::Full) {
                let region =
                    checked_range(copy.destination_offset, copy.size, destination.desc.size)?;
                writes
                    .entry(copy.destination)
                    .or_default()
                    .extend(region, destination.desc.size);
            }
        }
        for (index, copy) in self.copy_regions(batch).enumerate() {
            let copy = copy?;
            let source = self.buffer(copy.source)?;
            let destination = self.buffer(copy.destination)?;
            ensure!(
                copy.source != copy.destination,
                "cannot copy a buffer into itself"
            );
            ensure!(
                source.desc.role != BufferRole::Readback,
                "readback buffers cannot be copy sources"
            );
            ensure!(
                destination.desc.role != BufferRole::Upload,
                "upload buffers cannot be copy destinations"
            );
            let source_range = checked_range(copy.source_offset, copy.size, source.desc.size)?;
            let destination_range =
                checked_range(copy.destination_offset, copy.size, destination.desc.size)?;
            ensure!(
                source
                    .initialized
                    .covers(source_range, writes.get(&copy.source)),
                "copy source has uninitialized data"
            );
            if index + 1 != batch.len() && !matches!(destination.initialized, Initialized::Full) {
                writes
                    .entry(copy.destination)
                    .or_default()
                    .extend(destination_range, destination.desc.size);
            }
        }
        Ok(())
    }

    /// Call after a validated full-buffer write completes.
    pub fn mark_written(&mut self, handle: BufferHandle) {
        self.0
            .get_mut(handle.0)
            .expect("validated buffer handle")
            .initialized = Initialized::Full;
    }

    /// Call after a validated range write completes.
    pub fn mark_range_written(&mut self, handle: BufferHandle, range: Range<usize>) {
        let buffer = self.0.get_mut(handle.0).expect("validated buffer handle");
        buffer.initialized.extend(range, buffer.desc.size);
    }

    /// Call after a validated batch completes on the device.
    pub fn mark_copied(&mut self, copies: &[BufferCopy]) {
        for copy in copies {
            self.mark_written(copy.destination);
        }
    }

    /// Call after a validated batch completes on the device.
    pub fn mark_batch_copied(&mut self, batch: BufferCopyBatch<'_>) {
        match batch {
            BufferCopyBatch::Whole(copies) => self.mark_copied(copies),
            BufferCopyBatch::Regions(copies) => {
                for copy in copies {
                    self.mark_range_written(
                        copy.destination,
                        copy.destination_offset..copy.destination_offset + copy.size,
                    );
                }
            }
        }
    }

    pub fn readable(&self, handle: BufferHandle) -> Result<&T> {
        let buffer = self.readback(handle)?;
        ensure!(
            matches!(buffer.initialized, Initialized::Full),
            "readback buffer has uninitialized data"
        );
        Ok(&buffer.value)
    }

    pub fn readable_range(&self, handle: BufferHandle, offset: usize, size: usize) -> Result<&T> {
        let buffer = self.readback(handle)?;
        let range = checked_range(offset, size, buffer.desc.size)?;
        ensure!(
            buffer.initialized.covers(range, None),
            "readback buffer has uninitialized data"
        );
        Ok(&buffer.value)
    }

    fn readback(&self, handle: BufferHandle) -> Result<&Buffer<T>> {
        let buffer = self.buffer(handle)?;
        ensure!(
            buffer.desc.role == BufferRole::Readback,
            "read requires a readback buffer"
        );
        Ok(buffer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_batches_leave_slot_state_unchanged() -> Result<()> {
        let desc = |role| BufferDesc { size: 12, role };
        let mut slots = BufferSlots::default();
        let upload = slots.insert(desc(BufferRole::Upload), 1);
        let device = slots.insert(desc(BufferRole::Device), 2);
        let readback = slots.insert(desc(BufferRole::Readback), 3);
        let copy = |source, destination| BufferCopy {
            source,
            destination,
        };
        let writes = [copy(upload, device), copy(device, readback)];

        assert!(slots.validate_copies(&writes).is_err());
        assert!(slots.validate_write(upload, &[0; 8]).is_err());
        slots.validate_write(upload, &[0; 12])?;
        slots.mark_written(upload);
        assert!(slots.validate_copies(&[writes[1], writes[0]]).is_err());
        assert!(
            slots
                .validate_copies(&[writes[0], copy(device, upload)])
                .is_err()
        );
        assert!(slots.validate_copies(&[writes[1]]).is_err());
        assert!(slots.readable(readback).is_err());

        slots.validate_copies(&writes)?;
        assert!(slots.readable(readback).is_err());
        slots.mark_copied(&writes);
        assert_eq!(*slots.readable(readback)?, 3);
        assert_eq!(slots.remove(readback)?, 3);
        let replacement = slots.insert(desc(BufferRole::Readback), 4);
        assert!(slots.get(readback).is_err());
        assert!(slots.readable(replacement).is_err());
        Ok(())
    }

    #[test]
    fn initialization_merges_persisted_and_pending_ranges_without_filling_gaps() {
        let mut persisted = Initialized::default();
        persisted.extend(4..8, 24);
        persisted.extend(12..16, 24);
        persisted.extend(20..24, 24);
        let mut pending = Initialized::default();
        pending.extend(0..4, 24);
        pending.extend(8..12, 24);
        assert!(persisted.covers(0..16, Some(&pending)));
        assert!(!persisted.covers(0..20, Some(&pending)));
        assert!(!persisted.covers(0..4, None));
        persisted.extend(0..12, 24);
        assert!(persisted.covers(0..16, None));
        assert!(!persisted.covers(0..24, None));
        persisted.extend(8..20, 24);
        assert!(matches!(persisted, Initialized::Full));
    }
}
