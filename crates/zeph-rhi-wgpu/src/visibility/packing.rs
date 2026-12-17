use half::f16;
use wgpu::{VertexAttribute, VertexBufferLayout, VertexFormat};
use zeph_rhi::VisibilityMaterialVertex as Vertex;

use super::INDEXED_BASIS_BUFFERS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MaterialPacking {
    color: bool,
    emissive: bool,
    surface: bool,
    shared_base: bool,
    shared_detail: bool,
}

pub(crate) struct MaterialLayout {
    attributes: [VertexAttribute; 9],
    pub(super) stride: usize,
}

impl MaterialPacking {
    pub(super) fn select(chunks: &[&[Vertex]]) -> Self {
        let mut packing = Self {
            color: true,
            emissive: true,
            surface: true,
            shared_base: true,
            shared_detail: true,
        };
        for &chunk in chunks {
            for v in chunk {
                packing.color = packing.color && exact_half(v.color);
                packing.emissive = packing.emissive && exact_half(v.emissive_occlusion);
                packing.surface = packing.surface && exact_half(v.surface);
                packing.shared_base &= v.uv.map(f32::to_bits)
                    == [v.metal_normal_uv[0], v.metal_normal_uv[1]].map(f32::to_bits);
                packing.shared_detail &= v.metal_normal_uv.map(f32::to_bits)
                    == v.occlusion_emissive_uv.map(f32::to_bits);
                if packing == Self::default() {
                    return packing;
                }
            }
        }
        packing
    }

    pub(crate) fn layout(self) -> MaterialLayout {
        let mut attributes: [VertexAttribute; 9] =
            INDEXED_BASIS_BUFFERS[0].attributes.try_into().unwrap();
        for (index, half) in [(1, self.color), (5, self.emissive), (6, self.surface)] {
            if half {
                attributes[index].format = VertexFormat::Float16x4;
            }
        }
        let mut stride = 0;
        for (index, attribute) in attributes.iter_mut().enumerate() {
            if (index == 2 && self.shared_base) || (index == 8 && self.shared_detail) {
                continue;
            }
            attribute.offset = stride;
            stride += attribute.format.size();
        }
        // Identical UV sets can share the same bytes across shader locations.
        if self.shared_base {
            attributes[2].offset = attributes[7].offset;
        }
        if self.shared_detail {
            attributes[8].offset = attributes[7].offset;
        }
        MaterialLayout {
            attributes,
            stride: stride as usize,
        }
    }

    pub(super) fn encode(self, chunk: &[Vertex], bytes: &mut Vec<u8>) {
        bytes.clear();
        for vertex in chunk {
            bytes.extend_from_slice(bytemuck::bytes_of(&vertex.position));
            write_material(bytes, vertex.color, self.color);
            if !self.shared_base {
                bytes.extend_from_slice(bytemuck::bytes_of(&vertex.uv));
            }
            bytes.extend_from_slice(bytemuck::bytes_of(&vertex.normal_roughness));
            bytes.extend_from_slice(bytemuck::bytes_of(&vertex.tangent));
            write_material(bytes, vertex.emissive_occlusion, self.emissive);
            write_material(bytes, vertex.surface, self.surface);
            bytes.extend_from_slice(bytemuck::bytes_of(&vertex.metal_normal_uv));
            if !self.shared_detail {
                bytes.extend_from_slice(bytemuck::bytes_of(&vertex.occlusion_emissive_uv));
            }
        }
    }
}

impl MaterialLayout {
    pub(crate) fn buffers(&self) -> [VertexBufferLayout<'_>; 3] {
        let [base, instances, basis] = INDEXED_BASIS_BUFFERS;
        [
            VertexBufferLayout {
                array_stride: self.stride as u64,
                attributes: &self.attributes,
                step_mode: base.step_mode,
            },
            instances,
            basis,
        ]
    }
}

fn exact_half(values: [f32; 4]) -> bool {
    values.into_iter().all(|value| {
        let half = f16::from_f32(value);
        (value == 0.0 || half.is_normal()) && half.to_f32().to_bits() == value.to_bits()
    })
}

fn write_material(bytes: &mut Vec<u8>, values: [f32; 4], half: bool) {
    if half {
        let bits = values.map(|value| f16::from_f32(value).to_bits());
        bytes.extend_from_slice(bytemuck::bytes_of(&bits));
    } else {
        bytes.extend_from_slice(bytemuck::bytes_of(&values));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl crate::visibility::Visibility {
        pub(crate) fn set_compact_vertices(&mut self, enabled: bool) {
            self.compact_vertices = enabled && !self.ray_shadows;
        }
    }

    fn sample() -> Vertex {
        Vertex {
            position: [-0.1, 0.1234, 0.5],
            color: [0.125, 0.75, 0.5, 1.0],
            uv: [12.891, -0.0],
            normal_roughness: [0.2, 0.3, 0.4, 1.9],
            tangent: [1.0, -0.4, 0.71, -1.0],
            emissive_occlusion: [16.0, 0.25, 0.75, 0.5],
            surface: [0.0, -1.0, 0.5, 2.0],
            metal_normal_uv: [12.891, -0.0, 0.678, 1.1],
            occlusion_emissive_uv: [12.891, -0.0, 0.678, 1.1],
        }
    }

    #[test]
    fn compact_attributes_reconstruct_every_vertex_bit_across_chunks() {
        let first = sample();
        for mask in 0u32..32 {
            let mut last = sample();
            if mask & 1 != 0 {
                last.color[1] = 0.1;
            }
            if mask & 2 != 0 {
                last.emissive_occlusion[0] = 100_000.0;
            }
            if mask & 4 != 0 {
                last.surface[1] = 2.0f32.powi(-20);
            }
            if mask & 8 != 0 {
                last.uv[1] = 0.0;
            }
            if mask & 16 != 0 {
                last.occlusion_emissive_uv[3] = 1.11;
            }
            let packing = MaterialPacking::select(&[&[first], &[last]]);
            let layout = packing.layout();
            let [vertices, instances, basis] = layout.buffers();
            let [original, original_instances, original_basis] = INDEXED_BASIS_BUFFERS;
            assert_eq!(instances, original_instances);
            assert_eq!(basis, original_basis);
            let expected = 84 + 8 * (mask.count_ones() + (mask >> 4));
            assert_eq!(vertices.array_stride, u64::from(expected));
            let mut encoded = Vec::new();
            packing.encode(&[first, last], &mut encoded);
            assert_eq!(encoded.len(), 2 * layout.stride);
            for (vertex, bytes) in [first, last]
                .iter()
                .zip(encoded.chunks_exact(layout.stride))
            {
                let mut decoded = Vec::new();
                for (attribute, source) in vertices.attributes.iter().zip(original.attributes) {
                    assert_eq!(attribute.shader_location, source.shader_location);
                    assert_eq!(attribute.offset % 4, 0);
                    let start = attribute.offset as usize;
                    let raw = &bytes[start..start + attribute.format.size() as usize];
                    if attribute.format == VertexFormat::Float16x4 {
                        for &half in raw.as_chunks::<2>().0 {
                            let value = f16::from_ne_bytes(half);
                            decoded.extend_from_slice(&value.to_f32().to_ne_bytes());
                        }
                    } else {
                        assert_eq!(attribute.format, source.format);
                        decoded.extend_from_slice(raw);
                    }
                }
                assert_eq!(decoded, bytemuck::bytes_of(vertex));
            }
        }
    }
}
