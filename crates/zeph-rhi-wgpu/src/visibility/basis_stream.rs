use anyhow::Result;
use wgpu::BufferUsages as Usage;
use zeph_rhi::ResidentVisibilityInstances;

use super::buffer;
use crate::gpu_errors;

type Columns = [[f32; 4]; 3];
const MAX_PATCH_RANGES: usize = 8;

#[derive(Default)]
pub(super) struct BasisStream {
    buffer: Option<wgpu::Buffer>,
    active: bool,
}

impl BasisStream {
    pub(super) fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        columns: &[Columns],
    ) -> Result<()> {
        if columns.is_empty() {
            self.active = false;
            return Ok(());
        }
        let bytes = bytemuck::cast_slice(columns);
        let size = bytes.len() as u64;
        if self
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.size() < size)
        {
            self.buffer = Some(gpu_errors(device, "creating indexed basis stream", || {
                buffer(
                    device,
                    "Indexed basis stream",
                    size.next_power_of_two(),
                    Usage::VERTEX | Usage::COPY_DST,
                )
            })?);
        }
        queue.write_buffer(self.buffer.as_ref().unwrap(), 0, bytes);
        self.active = true;
        Ok(())
    }

    pub(super) fn get(&self) -> Option<&wgpu::Buffer> {
        self.buffer.as_ref().filter(|_| self.active)
    }

    fn patch(&self, queue: &wgpu::Queue, current: &[Columns], next: &[Columns]) -> bool {
        let Some(buffer) = self.get().filter(|_| current.len() == next.len()) else {
            return false;
        };
        let mut ranges: [std::ops::Range<usize>; MAX_PATCH_RANGES] = Default::default();
        let mut count = 0;
        for (slot, (current, next)) in current.iter().zip(next).enumerate() {
            if current == next {
                continue;
            }
            if count > 0 && ranges[count - 1].end == slot {
                ranges[count - 1].end += 1;
            } else if count < ranges.len() {
                ranges[count] = slot..slot + 1;
                count += 1;
            } else {
                return false;
            }
        }
        for range in &ranges[..count] {
            let offset = (range.start * size_of::<Columns>()) as u64;
            queue.write_buffer(buffer, offset, bytemuck::cast_slice(&next[range.clone()]));
        }
        true
    }
}

#[derive(Default)]
pub(super) struct CameraBasisStream {
    stream: BasisStream,
    current: Vec<Columns>,
    next: Vec<Columns>,
}

impl CameraBasisStream {
    pub(super) fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        resident: Option<&ResidentVisibilityInstances>,
        slots: Option<&[u32]>,
    ) -> Result<bool> {
        self.next.clear();
        if let Some(resident) = resident.filter(|resident| !resident.bases().is_empty()) {
            let column = |slot| resident.basis_vertex_columns(slot);
            if let Some(slots) = slots {
                self.next
                    .extend(slots.iter().map(|&slot| column(slot as usize)));
            } else {
                self.next.extend((0..resident.len()).map(column));
            }
        }
        if self.next != self.current {
            if !self.stream.patch(queue, &self.current, &self.next) {
                self.stream.write(device, queue, &self.next)?;
            }
            std::mem::swap(&mut self.current, &mut self.next);
            return Ok(!self.current.is_empty());
        }
        Ok(false)
    }

    pub(super) fn get(&self) -> Option<&wgpu::Buffer> {
        self.stream.get()
    }
}
