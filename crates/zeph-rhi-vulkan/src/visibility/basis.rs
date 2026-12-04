use std::rc::Rc;

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::ResidentVisibilityInstances;

use crate::{buffer::HostBuffer, context::Gpu};

pub(super) type BasisVertex = [[f32; 4]; 3];

#[derive(Default)]
pub(super) struct BasisBuffer {
    buffer: Option<HostBuffer>,
    active: bool,
}

impl BasisBuffer {
    pub fn prepare_resident(
        &mut self,
        gpu: &Rc<Gpu>,
        resident: &ResidentVisibilityInstances,
        source_slots: Option<&[u32]>,
        vertices: &mut Vec<BasisVertex>,
    ) -> Result<()> {
        vertices.clear();
        if resident.bases().is_empty() {
            return self.prepare(gpu, vertices);
        }
        let count = source_slots.map_or(resident.len(), <[u32]>::len);
        vertices
            .try_reserve(count)
            .context("allocate Vulkan visible bases")?;
        let mut active = false;
        vertices.extend((0..count).map(|index| {
            let slot = source_slots.map_or(index, |slots| slots[index] as usize);
            let columns = resident.basis_vertex_columns(slot);
            active |= columns[0][3] != 0.0;
            columns
        }));
        self.prepare(gpu, if active { vertices } else { &[] })
    }

    pub fn prepare(&mut self, gpu: &Rc<Gpu>, vertices: &[BasisVertex]) -> Result<()> {
        self.active = false;
        if vertices.is_empty() {
            return Ok(());
        }
        let bytes = bytemuck::cast_slice(vertices);
        if self
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.allocation().size < bytes.len())
        {
            self.buffer = Some(HostBuffer::new(
                gpu.clone(),
                bytes
                    .len()
                    .checked_next_power_of_two()
                    .context("indexed basis buffer size overflow")?,
                vk::BufferUsageFlags::VERTEX_BUFFER,
                vk::MemoryPropertyFlags::HOST_COHERENT,
            )?);
        }
        self.buffer.as_ref().unwrap().write(&[bytes])?;
        self.active = true;
        Ok(())
    }

    pub fn handle(&self) -> Option<vk::Buffer> {
        self.active.then(|| self.buffer.as_ref().unwrap().handle())
    }
}
