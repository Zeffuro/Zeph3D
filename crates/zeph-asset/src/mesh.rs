use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use glam::Vec3;
use serde::Deserialize;

use crate::{Asset, AssetKind, Dependency, MAX_FILE_BYTES, Reader};

mod imported;
mod lod;
mod tangents;
mod uv;
pub use imported::{
    ImportedAlphaMode, ImportedMagFilter, ImportedMaterial, ImportedMinFilter, ImportedSampler,
    ImportedWrap, MeshMaterials, embedded_texture_id, is_shared_gltf_texture_id,
};
pub use lod::{MAX_MESH_LODS, MeshLod};
pub use uv::MeshUvSets;

const VERTEX_BYTES: usize = 12 * size_of::<f32>();
const MATERIAL_BYTES: usize = 2 * size_of::<f32>();
pub(crate) const MAX_PRIMITIVES: usize = 16_384;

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
    pub sidedness: MeshSidedness,
    pub uv_sets: Option<MeshUvSets>,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MeshSidedness {
    #[default]
    Legacy = 0,
    Front = 1,
    Double = 2,
}

impl MeshSidedness {
    pub(crate) fn read(data: &mut Reader<'_>) -> Result<Self> {
        match data.take(1)?[0] {
            0 => Ok(Self::Legacy),
            1 => Ok(Self::Front),
            2 => Ok(Self::Double),
            _ => bail!("invalid mesh primitive sidedness"),
        }
    }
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
    imported_materials: Option<Arc<MeshMaterials>>,
    shared_texture_dependencies: Arc<[Dependency]>,
    has_sidedness: bool,
    has_separate_uvs: bool,
    authored_tangents: Vec<Option<Vec<[f32; 4]>>>,
    lods: Vec<MeshLod>,
}

impl MeshPrimitive {
    pub fn validate(&self) -> Result<()> {
        self.material.validate()?;
        if let Some(sets) = &self.uv_sets {
            sets.validate(self.vertices.len())?;
        }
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
    pub const IMPORTED_MATERIALS_SCHEMA_VERSION: u16 = 3;
    pub const IMPORTED_SAMPLERS_SCHEMA_VERSION: u16 = 4;
    pub const SIDEDNESS_SCHEMA_VERSION: u16 = 5;
    pub const UV_SETS_SCHEMA_VERSION: u16 = 6;
    pub const LOD_SCHEMA_VERSION: u16 = 7;
    pub const AUTHORED_TANGENTS_SCHEMA_VERSION: u16 = 8;

    pub fn new(primitives: Vec<MeshPrimitive>) -> Result<Self> {
        Self::from_primitives(primitives, MATERIAL_BYTES)
    }

    fn from_primitives(primitives: Vec<MeshPrimitive>, material_bytes: usize) -> Result<Self> {
        ensure!(
            !primitives.is_empty() && primitives.len() <= MAX_PRIMITIVES,
            "invalid mesh primitive count"
        );
        let has_sidedness = primitives
            .iter()
            .any(|primitive| primitive.sidedness != MeshSidedness::Legacy);
        let has_separate_uvs = primitives
            .iter()
            .any(|primitive| primitive.uv_sets.is_some());
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let material_flag = usize::from(has_sidedness || has_separate_uvs);
        let mut payload_size = 28 + material_flag;
        for primitive in &primitives {
            primitive.validate()?;
            payload_size += 8
                + material_bytes
                + material_flag
                + usize::from(has_separate_uvs)
                + primitive
                    .uv_sets
                    .as_ref()
                    .map_or(0, MeshUvSets::encoded_bytes)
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
            imported_materials: None,
            shared_texture_dependencies: Arc::default(),
            has_sidedness,
            has_separate_uvs,
            authored_tangents: Vec::new(),
            lods: Vec::new(),
        })
    }

    pub fn with_materials(self, data: MeshMaterials) -> Result<Self> {
        self.with_material_dependencies(data, &[])
    }

    pub fn with_material_dependencies(
        mut self,
        data: MeshMaterials,
        dependencies: &[Dependency],
    ) -> Result<Self> {
        let shared = data.validate_dependencies(
            self.primitives.len(),
            self.geometry_bytes()
                + tangents::encoded_bytes(&self.authored_tangents)
                + lod::validated_bytes(&self.primitives, &self.lods)?,
            dependencies,
        )?;
        for (primitive, slot) in self.primitives.iter().zip(&data.primitive_materials) {
            if let Some(uv_sets) = &primitive.uv_sets {
                uv_sets.validate_roles(slot.map(|index| &data.materials[usize::from(index)]))?;
            }
        }
        self.imported_materials = Some(Arc::new(data));
        self.shared_texture_dependencies = shared.into();
        Ok(self)
    }

    pub fn with_authored_tangents(mut self, channels: Vec<Option<Vec<[f32; 4]>>>) -> Result<Self> {
        tangents::validate(&self.primitives, &channels)?;
        self.authored_tangents = channels;
        ensure!(
            self.encoded_base_bytes()? + lod::validated_bytes(&self.primitives, &self.lods)?
                <= MAX_FILE_BYTES,
            "mesh with authored tangents exceeds the payload size limit"
        );
        Ok(self)
    }

    pub fn authored_tangents(&self, primitive: usize) -> Option<&[[f32; 4]]> {
        self.authored_tangents.get(primitive)?.as_deref()
    }

    fn encoded_base_bytes(&self) -> Result<usize> {
        let material_bytes = self
            .imported_materials
            .as_ref()
            .map_or(Ok(0), |materials| materials.encoded_bytes())?;
        Ok(self.geometry_bytes()
            + material_bytes
            + tangents::encoded_bytes(&self.authored_tangents))
    }

    fn geometry_bytes(&self) -> usize {
        let sidedness_bytes = usize::from(self.has_sidedness || self.has_separate_uvs);
        28 + sidedness_bytes
            + self
                .primitives
                .iter()
                .map(|primitive| {
                    8 + MATERIAL_BYTES
                        + sidedness_bytes
                        + usize::from(self.has_separate_uvs)
                        + primitive
                            .uv_sets
                            .as_ref()
                            .map_or(0, MeshUvSets::encoded_bytes)
                        + primitive.vertices.len() * VERTEX_BYTES
                        + primitive.indices.len() * size_of::<u32>()
                })
                .sum::<usize>()
    }

    pub fn schema_version(&self) -> u16 {
        if self.lods.is_empty() {
            self.base_schema_version()
        } else {
            Self::LOD_SCHEMA_VERSION
        }
    }

    fn base_schema_version(&self) -> u16 {
        if self.authored_tangents.is_empty() {
            self.geometry_schema_version()
        } else {
            Self::AUTHORED_TANGENTS_SCHEMA_VERSION
        }
    }

    fn geometry_schema_version(&self) -> u16 {
        if self.has_separate_uvs {
            return Self::UV_SETS_SCHEMA_VERSION;
        }
        if self.has_sidedness {
            return Self::SIDEDNESS_SCHEMA_VERSION;
        }
        match &self.imported_materials {
            Some(materials) if materials.has_samplers() => Self::IMPORTED_SAMPLERS_SCHEMA_VERSION,
            Some(_) => Self::IMPORTED_MATERIALS_SCHEMA_VERSION,
            None => Self::SCHEMA_VERSION,
        }
    }

    pub fn has_sidedness(&self) -> bool {
        self.has_sidedness
    }

    pub fn has_separate_uvs(&self) -> bool {
        self.has_separate_uvs
    }

    pub fn imported_materials(&self) -> Option<&MeshMaterials> {
        self.imported_materials.as_deref()
    }

    pub fn shared_texture_dependencies(&self) -> &[Dependency] {
        &self.shared_texture_dependencies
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
        if !self.lods.is_empty() {
            bytes.extend(self.base_schema_version().to_le_bytes());
        }
        if !self.authored_tangents.is_empty() {
            bytes.extend(self.geometry_schema_version().to_le_bytes());
        }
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
            if self.has_sidedness || self.has_separate_uvs {
                bytes.push(primitive.sidedness as u8);
            }
            for vertex in &primitive.vertices {
                write_floats(&mut bytes, vertex.position);
                write_floats(&mut bytes, vertex.normal);
                write_floats(&mut bytes, vertex.uv);
                write_floats(&mut bytes, vertex.color);
            }
            for index in &primitive.indices {
                bytes.extend(index.to_le_bytes());
            }
            if self.has_separate_uvs {
                if let Some(sets) = &primitive.uv_sets {
                    sets.write(&mut bytes);
                } else {
                    bytes.push(0);
                }
            }
        }
        if self.has_sidedness || self.has_separate_uvs {
            bytes.push(u8::from(self.imported_materials.is_some()));
        }
        if let Some(materials) = &self.imported_materials {
            materials.write(&mut bytes);
        }
        tangents::write(&self.authored_tangents, &mut bytes);
        if !self.lods.is_empty() {
            MeshLod::write_all(&self.lods, &mut bytes);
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
            asset.payload.len() <= MAX_FILE_BYTES,
            "mesh payload exceeds the size limit"
        );
        let mut data = Reader(asset.payload);
        let lods = asset.schema_version == Self::LOD_SCHEMA_VERSION;
        let base_version = if lods {
            data.u16()?
        } else {
            asset.schema_version
        };
        let has_authored_tangents = base_version == Self::AUTHORED_TANGENTS_SCHEMA_VERSION;
        let base_version = if has_authored_tangents {
            data.u16()?
        } else {
            base_version
        };
        let min_version = if lods || has_authored_tangents {
            Self::SCHEMA_VERSION
        } else {
            1
        };
        ensure!(
            (min_version..=Self::UV_SETS_SCHEMA_VERSION).contains(&base_version),
            "unsupported mesh schema version {}",
            asset.schema_version
        );
        let has_material = base_version != 1;
        let has_sidedness = base_version >= Self::SIDEDNESS_SCHEMA_VERSION;
        let has_separate_uvs = base_version == Self::UV_SETS_SCHEMA_VERSION;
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
            let sidedness = if has_sidedness {
                MeshSidedness::read(&mut data)?
            } else {
                MeshSidedness::Legacy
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
            let uv_sets = if has_separate_uvs {
                MeshUvSets::read(&mut data, vertex_count)?
            } else {
                None
            };
            primitives.push(MeshPrimitive {
                vertices,
                indices,
                material,
                sidedness,
                uv_sets,
            });
        }
        let mesh =
            Self::from_primitives(primitives, if has_material { MATERIAL_BYTES } else { 0 })?;
        ensure!(
            mesh.bounds == stored_bounds,
            "mesh bounds do not match its vertices"
        );
        let has_imported = if has_sidedness {
            match data.take(1)?[0] {
                0 => false,
                1 => true,
                _ => bail!("invalid mesh material table flag"),
            }
        } else {
            base_version >= Self::IMPORTED_MATERIALS_SCHEMA_VERSION
        };
        let mesh = if has_imported {
            mesh.with_material_dependencies(MeshMaterials::read(&mut data)?, &asset.dependencies)?
        } else {
            ensure!(
                !has_separate_uvs,
                "separate UV sets require an imported material table"
            );
            mesh
        };
        if has_authored_tangents || base_version >= Self::IMPORTED_MATERIALS_SCHEMA_VERSION {
            ensure!(
                mesh.geometry_schema_version() == base_version,
                "mesh metadata does not match the payload version"
            );
        }
        let mesh = if has_authored_tangents {
            let channels = tangents::read(mesh.primitives(), &mut data)?;
            mesh.with_authored_tangents(channels)?
        } else {
            mesh
        };
        let mesh = if lods {
            let levels = MeshLod::read_all(mesh.primitives(), &mut data)?;
            mesh.with_lods(levels)?
        } else {
            mesh
        };
        ensure!(data.0.is_empty(), "unexpected data after mesh payload");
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
mod tests;
