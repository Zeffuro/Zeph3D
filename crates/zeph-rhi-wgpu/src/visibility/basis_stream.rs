use anyhow::Result;
use wgpu::BufferUsages as Usage;
use zeph_rhi::ResidentVisibilityInstances;

use super::buffer;
use crate::gpu_errors;

type Column = [f32; 4];
type Columns = [Column; 3];
const MAX_PATCH_RANGES: usize = 8;

pub(crate) const HDR_BASIS: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: size_of::<[Column; 5]>() as u64,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &wgpu::vertex_attr_array![
        11 => Float32x4, 12 => Float32x4, 13 => Float32x4, 14 => Float32x4, 15 => Float32x4
    ],
};

pub(crate) fn prepared_normals(device: &wgpu::Device) -> bool {
    device.limits().max_vertex_attributes >= 16
}

fn with_normals([x, y, mut z]: Columns) -> [Column; 5] {
    if x[3] == 0.0 {
        return [[0.0; 4]; 5];
    }
    let [a, b, c] = [x, y, z].map(|column| glam::Vec3::new(column[0], column[1], column[2]) / y[3]);
    let [u, v, w] = [b.cross(c), c.cross(a), a.cross(b)];
    // The ninth cofactor fits in the unused component of the position basis.
    z[3] = w.z;
    [x, y, z, u.extend(w.x).to_array(), v.extend(w.y).to_array()]
}

#[derive(Default)]
pub(super) struct BasisStream {
    buffer: Option<wgpu::Buffer>,
    active: bool,
}

impl BasisStream {
    pub(super) fn write<T: bytemuck::Pod>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        columns: &[T],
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

    fn patch(&self, queue: &wgpu::Queue, current: &[Column], next: &[Column]) -> bool {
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
            let offset = (range.start * size_of::<Column>()) as u64;
            queue.write_buffer(buffer, offset, bytemuck::cast_slice(&next[range.clone()]));
        }
        true
    }
}

#[derive(Default)]
pub(super) struct CameraBasisStream {
    stream: BasisStream,
    normals: bool,
    current: Vec<Column>,
    next: Vec<Column>,
}

impl CameraBasisStream {
    pub(super) fn set_normals(&mut self, normals: bool) -> bool {
        let changed = self.normals != normals;
        self.normals = normals;
        changed && !self.current.is_empty()
    }

    pub(super) fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        resident: Option<&ResidentVisibilityInstances>,
        slots: Option<&[u32]>,
    ) -> Result<bool> {
        self.next.clear();
        if let Some(resident) = resident.filter(|resident| !resident.bases().is_empty()) {
            let mut append = |slot| {
                let columns = resident.basis_vertex_columns(slot);
                if self.normals {
                    self.next.extend(with_normals(columns));
                } else {
                    self.next.extend(columns);
                }
            };
            if let Some(slots) = slots {
                for &slot in slots {
                    append(slot as usize);
                }
            } else {
                (0..resident.len()).for_each(append);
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

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat3, Vec3};
    use zeph_rhi::VisibilityBasis;

    #[test]
    fn prepared_basis_preserves_slot_position_and_inverse_transpose() -> Result<()> {
        assert_eq!(with_normals([[0.0; 4]; 3]), [[0.0; 4]; 5]);
        assert_eq!(HDR_BASIS.array_stride, 80);
        for scale in [1.0e-25, 1.0, 1.0e25] {
            let columns = [[1.0, 0.5, -0.75], [0.25, 2.0, 0.75], [0.5, -0.5, 1.25]];
            let basis = VisibilityBasis::from_columns(columns.map(|c| c.map(|v| v * scale)))?;
            let mut input = basis.vertex_columns();
            input[0][3] = 37.0;
            let [x, y, z, u, v] = with_normals(input);
            assert_eq!(x, input[0]);
            assert_eq!(y, input[1]);
            assert_eq!(z[..3], input[2][..3]);
            let cofactor = Mat3::from_cols(
                Vec3::from_slice(&u),
                Vec3::from_slice(&v),
                Vec3::new(u[3], v[3], z[3]),
            );
            for n in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::new(0.2, 0.5, -0.1)] {
                let expected = Vec3::from_array(basis.normal(n.to_array()));
                assert!((cofactor * n).normalize().abs_diff_eq(expected, 1e-6));
            }
        }
        Ok(())
    }
}
