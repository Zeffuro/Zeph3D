use std::collections::HashSet;

use anyhow::{Context, Result, ensure};

use crate::slots::{SlotKey, Slots};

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

pub trait BufferDevice {
    fn adapter_name(&self) -> &str;
    fn driver_info(&self) -> Option<&str> {
        None
    }

    fn create_buffer(&mut self, desc: BufferDesc) -> Result<BufferHandle>;
    fn write_upload(&mut self, handle: BufferHandle, bytes: &[u8]) -> Result<()>;

    /// Validates the entire batch before submission and waits for ordered copies to complete.
    fn submit_copies(&mut self, copies: &[BufferCopy]) -> Result<()>;

    fn read_buffer(&mut self, handle: BufferHandle) -> Result<Vec<u8>>;
    fn destroy_buffer(&mut self, handle: BufferHandle) -> Result<()>;
}

struct Buffer<T> {
    desc: BufferDesc,
    value: T,
    initialized: bool,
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
            initialized: false,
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
        let buffer = self.buffer(handle)?;
        ensure!(
            buffer.desc.role == BufferRole::Upload,
            "write requires an upload buffer"
        );
        ensure!(
            bytes.len() == buffer.desc.size,
            "write must initialize the entire upload buffer"
        );
        Ok(())
    }

    pub fn validate_copies(&self, copies: &[BufferCopy]) -> Result<()> {
        let mut writes = HashSet::new();
        for (index, copy) in copies.iter().enumerate() {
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
            ensure!(
                source.desc.size == destination.desc.size,
                "copy requires equally sized buffers"
            );
            ensure!(
                source.initialized || writes.contains(&copy.source),
                "copy source has uninitialized data"
            );
            if index + 1 != copies.len() {
                writes.insert(copy.destination);
            }
        }
        Ok(())
    }

    /// Call after a validated full-buffer write completes.
    pub fn mark_written(&mut self, handle: BufferHandle) {
        self.0
            .get_mut(handle.0)
            .expect("validated buffer handle")
            .initialized = true;
    }

    /// Call after a validated batch completes on the device.
    pub fn mark_copied(&mut self, copies: &[BufferCopy]) {
        for copy in copies {
            self.mark_written(copy.destination);
        }
    }

    pub fn readable(&self, handle: BufferHandle) -> Result<&T> {
        let buffer = self.buffer(handle)?;
        ensure!(
            buffer.desc.role == BufferRole::Readback,
            "read requires a readback buffer"
        );
        ensure!(buffer.initialized, "readback buffer has uninitialized data");
        Ok(&buffer.value)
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
}
