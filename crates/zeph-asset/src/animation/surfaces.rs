use anyhow::{Context, Result, bail, ensure};

use super::format::{write_count, write_floats};
use crate::mesh::MAX_PRIMITIVES;
use crate::{MAX_FILE_BYTES, MeshMaterial, MeshMaterials, MeshSidedness, MeshUvSets, Reader};

const SECTION_BYTES: usize = 9;
const PRIMITIVE_BYTES: usize = 18;

#[derive(Debug, PartialEq)]
pub struct SkinPrimitive {
    pub vertex_count: usize,
    pub index_count: usize,
    pub material: MeshMaterial,
    pub sidedness: MeshSidedness,
    pub uv_sets: Option<MeshUvSets>,
}

#[derive(Debug, PartialEq)]
pub struct SkinSurfaces {
    pub primitives: Vec<SkinPrimitive>,
    pub materials: Option<MeshMaterials>,
}

impl SkinSurfaces {
    pub(super) fn validate(
        &self,
        vertices: usize,
        indices: &[u32],
        core_bytes: usize,
    ) -> Result<()> {
        validate_count(self.primitives.len())?;
        let mut bytes = core_bytes + SECTION_BYTES;
        let mut vertex_start = 0_usize;
        let mut index_start = 0;
        for primitive in &self.primitives {
            ensure!(
                primitive.vertex_count > 0
                    && primitive.index_count > 0
                    && primitive.index_count.is_multiple_of(3),
                "skin primitive must contain indexed triangles"
            );
            let vertex_end = vertex_start
                .checked_add(primitive.vertex_count)
                .filter(|&end| end <= vertices)
                .context("skin primitive exceeds the vertex buffer")?;
            let remaining = indices
                .get(index_start..)
                .and_then(|tail| tail.get(..primitive.index_count))
                .context("skin primitive exceeds the index buffer")?;
            ensure!(
                remaining
                    .iter()
                    .all(|&index| (vertex_start..vertex_end).contains(&(index as usize))),
                "skin primitive index is outside its vertex span"
            );
            vertex_start = vertex_end;
            index_start += primitive.index_count;
            primitive.material.validate()?;
            bytes += PRIMITIVE_BYTES;
            if let Some(sets) = &primitive.uv_sets {
                sets.validate(primitive.vertex_count)?;
                bytes += sets.encoded_bytes();
            }
            ensure!(
                bytes <= MAX_FILE_BYTES,
                "animation surfaces exceed the size limit"
            );
        }
        ensure!(
            vertex_start == vertices && index_start == indices.len(),
            "skin primitives must partition the mesh buffers"
        );
        if let Some(materials) = &self.materials {
            materials.validate(self.primitives.len(), bytes)?;
        }
        for (index, primitive) in self.primitives.iter().enumerate() {
            if let Some(sets) = &primitive.uv_sets {
                let material = self.materials.as_ref().and_then(|materials| {
                    materials.primitive_materials[index]
                        .map(|slot| &materials.materials[usize::from(slot)])
                });
                sets.validate_roles(material)?;
            }
        }
        Ok(())
    }

    pub(super) fn write(&self, bytes: &mut Vec<u8>) {
        let length_offset = bytes.len();
        write_count(bytes, 0);
        let start = bytes.len();
        write_count(bytes, self.primitives.len());
        for primitive in &self.primitives {
            write_count(bytes, primitive.vertex_count);
            write_count(bytes, primitive.index_count);
            write_floats(
                bytes,
                [primitive.material.metallic, primitive.material.roughness],
            );
            bytes.push(primitive.sidedness as u8);
            if let Some(sets) = &primitive.uv_sets {
                sets.write(bytes);
            } else {
                bytes.push(0);
            }
        }
        bytes.push(u8::from(self.materials.is_some()));
        if let Some(materials) = &self.materials {
            materials.write(bytes);
        }
        let length = (bytes.len() - start) as u32;
        bytes[length_offset..start].copy_from_slice(&length.to_le_bytes());
    }

    pub(super) fn read(mut input: Reader<'_>, vertices: usize) -> Result<Self> {
        let count = input.u32()? as usize;
        validate_count(count)?;
        let mut vertices_left = vertices;
        let primitives = (0..count)
            .map(|_| {
                let vertex_count = input.u32()? as usize;
                let index_count = input.u32()? as usize;
                vertices_left = vertices_left
                    .checked_sub(vertex_count)
                    .context("skin primitive exceeds the vertex buffer")?;
                let [metallic, roughness] = input.floats()?;
                Ok(SkinPrimitive {
                    vertex_count,
                    index_count,
                    material: MeshMaterial {
                        metallic,
                        roughness,
                    },
                    sidedness: MeshSidedness::read(&mut input)?,
                    uv_sets: MeshUvSets::read(&mut input, vertex_count)?,
                })
            })
            .collect::<Result<_>>()?;
        let materials = match input.take(1)?[0] {
            0 => None,
            1 => Some(MeshMaterials::read(&mut input)?),
            _ => bail!("invalid skin material table flag"),
        };
        ensure!(
            input.0.is_empty(),
            "unexpected data after animation surfaces"
        );
        Ok(Self {
            primitives,
            materials,
        })
    }
}

fn validate_count(count: usize) -> Result<()> {
    ensure!(
        (1..=MAX_PRIMITIVES).contains(&count),
        "invalid skin primitive count"
    );
    Ok(())
}
