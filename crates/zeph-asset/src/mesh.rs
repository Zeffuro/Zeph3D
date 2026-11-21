use anyhow::{Context, Result, ensure};
use glam::Vec3;
use serde::Deserialize;

use crate::{Asset, AssetKind, MAX_FILE_BYTES, Reader};

const VERTEX_BYTES: usize = 12 * size_of::<f32>();
const MATERIAL_BYTES: usize = 2 * size_of::<f32>();
const MAX_PRIMITIVES: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Debug, PartialEq)]
pub struct MeshPrimitive {
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
    pub material: MeshMaterial,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshMaterial {
    pub metallic: f32,
    pub roughness: f32,
}

impl Default for MeshMaterial {
    fn default() -> Self {
        Self {
            metallic: 0.0,
            roughness: 0.65,
        }
    }
}

impl MeshMaterial {
    pub fn validate(self) -> Result<()> {
        ensure!(
            (0.0..=1.0).contains(&self.metallic),
            "mesh material metallic factor outside 0..=1"
        );
        ensure!(
            (0.0..=1.0).contains(&self.roughness),
            "mesh material roughness factor outside 0..=1"
        );
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
pub struct Mesh {
    bounds: Bounds,
    primitives: Vec<MeshPrimitive>,
}

impl MeshPrimitive {
    pub fn validate(&self) -> Result<()> {
        self.material.validate()?;
        ensure!(
            !self.vertices.is_empty()
                && !self.indices.is_empty()
                && self.indices.len().is_multiple_of(3),
            "mesh primitive must contain indexed triangles"
        );
        ensure!(
            self.indices
                .iter()
                .all(|&index| (index as usize) < self.vertices.len()),
            "mesh index is outside vertex buffer"
        );
        for vertex in &self.vertices {
            vertex.validate()?;
        }
        Ok(())
    }
}

impl MeshVertex {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.position
                .iter()
                .chain(&self.normal)
                .chain(&self.uv)
                .all(|value| value.is_finite()),
            "mesh vertex contains non-finite attributes"
        );
        ensure!(
            self.color.iter().all(|value| (0.0..=1.0).contains(value)),
            "mesh vertex color outside 0..=1"
        );
        Ok(())
    }
}

impl Mesh {
    pub const SCHEMA_VERSION: u16 = 2;

    pub fn new(primitives: Vec<MeshPrimitive>) -> Result<Self> {
        Self::from_primitives(primitives, MATERIAL_BYTES)
    }

    fn from_primitives(primitives: Vec<MeshPrimitive>, material_bytes: usize) -> Result<Self> {
        ensure!(
            !primitives.is_empty() && primitives.len() <= MAX_PRIMITIVES,
            "invalid mesh primitive count"
        );
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let mut payload_size = 28;
        for primitive in &primitives {
            primitive.validate()?;
            payload_size += 8
                + material_bytes
                + primitive_size(primitive.vertices.len(), primitive.indices.len())?;
            ensure!(
                payload_size <= MAX_FILE_BYTES,
                "mesh payload exceeds the size limit"
            );
            for vertex in &primitive.vertices {
                let position = Vec3::from_array(vertex.position);
                min = min.min(position);
                max = max.max(position);
            }
        }
        ensure!((max - min).is_finite(), "non-finite mesh bounds");
        Ok(Self {
            bounds: Bounds {
                min: min.into(),
                max: max.into(),
            },
            primitives,
        })
    }

    pub fn primitives(&self) -> &[MeshPrimitive] {
        &self.primitives
    }

    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    pub fn encode_payload(&self) -> Vec<u8> {
        let count = self.primitives.len() as u32;
        let mut bytes = Vec::new();
        bytes.extend(count.to_le_bytes());
        write_floats(&mut bytes, self.bounds.min);
        write_floats(&mut bytes, self.bounds.max);
        for primitive in &self.primitives {
            bytes.extend((primitive.vertices.len() as u32).to_le_bytes());
            bytes.extend((primitive.indices.len() as u32).to_le_bytes());
            write_floats(
                &mut bytes,
                [primitive.material.metallic, primitive.material.roughness],
            );
            for vertex in &primitive.vertices {
                write_floats(&mut bytes, vertex.position);
                write_floats(&mut bytes, vertex.normal);
                write_floats(&mut bytes, vertex.uv);
                write_floats(&mut bytes, vertex.color);
            }
            for index in &primitive.indices {
                bytes.extend(index.to_le_bytes());
            }
        }
        bytes
    }

    pub fn decode(asset: &Asset<'_>) -> Result<Self> {
        ensure!(
            asset.kind == AssetKind::Mesh,
            "asset {} is not a mesh",
            asset.id
        );
        ensure!(
            matches!(asset.schema_version, 1 | Self::SCHEMA_VERSION),
            "unsupported mesh schema version {}",
            asset.schema_version
        );
        let has_material = asset.schema_version == Self::SCHEMA_VERSION;
        let mut data = Reader(asset.payload);
        let count = data.u32()? as usize;
        ensure!(
            (1..=MAX_PRIMITIVES).contains(&count),
            "invalid mesh primitive count"
        );
        let stored_bounds = Bounds {
            min: data.floats()?,
            max: data.floats()?,
        };
        let mut primitives = Vec::with_capacity(count);
        for _ in 0..count {
            let vertex_count = data.u32()? as usize;
            let index_count = data.u32()? as usize;
            let material = if has_material {
                let [metallic, roughness] = data.floats()?;
                let material = MeshMaterial {
                    metallic,
                    roughness,
                };
                material.validate()?;
                material
            } else {
                MeshMaterial::default()
            };
            let mut input = Reader(data.take(primitive_size(vertex_count, index_count)?)?);
            let mut vertices = Vec::with_capacity(vertex_count);
            for _ in 0..vertex_count {
                vertices.push(MeshVertex {
                    position: input.floats()?,
                    normal: input.floats()?,
                    uv: input.floats()?,
                    color: input.floats()?,
                });
            }
            let indices = (0..index_count)
                .map(|_| input.u32())
                .collect::<Result<_>>()?;
            primitives.push(MeshPrimitive {
                vertices,
                indices,
                material,
            });
        }
        ensure!(data.0.is_empty(), "unexpected data after mesh primitives");
        let mesh =
            Self::from_primitives(primitives, if has_material { MATERIAL_BYTES } else { 0 })?;
        ensure!(
            mesh.bounds == stored_bounds,
            "mesh bounds do not match its vertices"
        );
        Ok(mesh)
    }
}

fn primitive_size(vertices: usize, indices: usize) -> Result<usize> {
    vertices
        .checked_mul(VERTEX_BYTES)
        .and_then(|bytes| bytes.checked_add(indices.checked_mul(size_of::<u32>())?))
        .filter(|&bytes| bytes <= MAX_FILE_BYTES)
        .context("mesh primitive exceeds the size limit")
}

fn write_floats(bytes: &mut Vec<u8>, values: impl IntoIterator<Item = f32>) {
    for value in values {
        bytes.extend(value.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetId, encode};

    #[test]
    fn mesh_roundtrip_and_structural_corruption() -> Result<()> {
        let id = AssetId::parse("mesh/test")?;
        let vertices =
            [[0.0, 0.0, 0.0], [1.0, 2.0, 0.0], [0.0, 1.0, 3.0]].map(|position| MeshVertex {
                position,
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 0.0],
                color: [1.0; 4],
            });
        let mesh = Mesh::new(vec![MeshPrimitive {
            vertices: vertices.to_vec(),
            indices: vec![0, 1, 2],
            material: MeshMaterial {
                metallic: 0.8,
                roughness: 0.25,
            },
        }])?;
        let mut payload = mesh.encode_payload();
        let data = encode(&id, AssetKind::Mesh, Mesh::SCHEMA_VERSION, &[], &payload)?;
        assert_eq!(Mesh::decode(&Asset::decode(&data)?)?, mesh);
        *payload.last_mut().unwrap() = 1;
        let data = encode(&id, AssetKind::Mesh, Mesh::SCHEMA_VERSION, &[], &payload)?;
        assert!(Mesh::decode(&Asset::decode(&data)?).is_err());
        let data = encode(&id, AssetKind::Mesh, 3, &[], &mesh.encode_payload())?;
        assert!(Mesh::decode(&Asset::decode(&data)?).is_err());
        for (start, value, factor) in [(36, f32::NAN, "metallic"), (40, 1.1, "roughness")] {
            let mut payload = mesh.encode_payload();
            payload[start..start + size_of::<f32>()].copy_from_slice(&value.to_le_bytes());
            let data = encode(&id, AssetKind::Mesh, Mesh::SCHEMA_VERSION, &[], &payload)?;
            assert!(
                Mesh::decode(&Asset::decode(&data)?)
                    .unwrap_err()
                    .to_string()
                    .contains(factor)
            );
        }
        Ok(())
    }

    #[test]
    fn migrates_the_shipped_v1_beacon() -> Result<()> {
        let bytes = include_bytes!("../../../projects/showcase/assets/mesh/beacon.zasset");
        let asset = Asset::decode(bytes)?;
        assert_eq!(asset.schema_version, 1);
        let mesh = Mesh::decode(&asset)?;
        assert_eq!(mesh.primitives().len(), 2);
        assert_eq!(mesh.primitives()[0].indices.len(), 54);
        assert_eq!(mesh.primitives()[1].indices.len(), 18);
        assert!(
            mesh.primitives()
                .iter()
                .all(|primitive| primitive.material == MeshMaterial::default())
        );
        let migrated = encode(
            &asset.id,
            asset.kind,
            Mesh::SCHEMA_VERSION,
            &asset.dependencies,
            &mesh.encode_payload(),
        )?;
        let migrated = Asset::decode(&migrated)?;
        assert_eq!(migrated.id, asset.id);
        assert!(migrated.dependencies_match(&asset.dependencies));
        assert_eq!(Mesh::decode(&migrated)?, mesh);
        Ok(())
    }
}
