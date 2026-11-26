use std::sync::Arc;

use anyhow::{Result, ensure};

use crate::{MeshPrimitive, MeshUvSets, Reader};

use super::Mesh;

pub const MAX_MESH_LODS: usize = 3;

#[derive(Debug, PartialEq)]
pub struct MeshLod {
    pub error: f32,
    pub indices: Vec<Vec<u32>>,
}

impl MeshLod {
    pub(super) fn write_all(levels: &[Self], out: &mut Vec<u8>) {
        out.push(levels.len() as u8);
        for level in levels {
            out.extend(level.error.to_le_bytes());
            for indices in &level.indices {
                out.extend((indices.len() as u32).to_le_bytes());
                for index in indices {
                    out.extend(index.to_le_bytes());
                }
            }
        }
    }

    pub(super) fn read_all(base: &[MeshPrimitive], reader: &mut Reader<'_>) -> Result<Vec<Self>> {
        let count = usize::from(reader.take(1)?[0]);
        ensure!(
            (1..=MAX_MESH_LODS).contains(&count),
            "invalid mesh LOD count"
        );
        let mut levels = Vec::with_capacity(count);
        for _ in 0..count {
            let [error] = reader.floats()?;
            let mut indices = Vec::with_capacity(base.len());
            for primitive in base {
                let count = reader.u32()? as usize;
                ensure!(
                    count <= primitive.indices.len(),
                    "mesh LOD exceeds base index count"
                );
                let mut bytes = Reader(reader.take(count * size_of::<u32>())?);
                indices.push((0..count).map(|_| bytes.u32()).collect::<Result<_>>()?);
            }
            levels.push(Self { error, indices });
        }
        Ok(levels)
    }
}

pub(super) fn validated_bytes(primitives: &[MeshPrimitive], levels: &[MeshLod]) -> Result<usize> {
    if levels.is_empty() {
        return Ok(0);
    }
    ensure!(levels.len() <= MAX_MESH_LODS, "invalid mesh LOD count");
    let mut previous: Vec<_> = primitives
        .iter()
        .map(|primitive| primitive.indices.len())
        .collect();
    let mut error = 0.0;
    let mut bytes = 3;
    for level in levels {
        ensure!(
            level.error.is_finite()
                && level.error >= error
                && level.indices.len() == primitives.len(),
            "invalid mesh LOD order, error or primitive count"
        );
        error = level.error;
        bytes += size_of::<f32>();
        let mut reduced = false;
        for ((primitive, indices), previous) in
            primitives.iter().zip(&level.indices).zip(&mut previous)
        {
            ensure!(
                !indices.is_empty()
                    && indices.len().is_multiple_of(3)
                    && indices.len() <= *previous,
                "mesh LOD primitive must contain a reduced or equal triangle list"
            );
            ensure!(
                indices
                    .iter()
                    .all(|&index| (index as usize) < primitive.vertices.len()),
                "mesh LOD index is outside vertex buffer"
            );
            reduced |= indices.len() < *previous;
            *previous = indices.len();
            bytes += (indices.len() + 1) * size_of::<u32>();
        }
        ensure!(
            reduced,
            "each mesh LOD must reduce the total triangle count"
        );
    }
    Ok(bytes)
}

impl Mesh {
    pub fn lods(&self) -> &[MeshLod] {
        &self.lods
    }

    pub fn with_lods(mut self, levels: Vec<MeshLod>) -> Result<Self> {
        let level_bytes = validated_bytes(&self.primitives, &levels)?;
        ensure!(
            self.encoded_base_bytes()? + level_bytes <= crate::MAX_FILE_BYTES,
            "mesh with LODs exceeds the payload size limit"
        );
        self.lods = levels;
        Ok(self)
    }

    pub fn lod_variant(&self, index: usize) -> Option<Self> {
        let level = self.lods.get(index)?;
        let mut authored_tangents = Vec::with_capacity(self.authored_tangents.len());
        let primitives = self
            .primitives
            .iter()
            .zip(&level.indices)
            .enumerate()
            .map(|(index, (primitive, indices))| {
                let (primitive, order) = compact(primitive, indices);
                if !self.authored_tangents.is_empty() {
                    authored_tangents.push(
                        self.authored_tangents(index)
                            .map(|channel| order.iter().map(|&index| channel[index]).collect()),
                    );
                }
                primitive
            })
            .collect();
        Some(Self {
            bounds: self.bounds,
            primitives,
            imported_materials: self.imported_materials.as_ref().map(Arc::clone),
            shared_texture_dependencies: Arc::clone(&self.shared_texture_dependencies),
            has_sidedness: self.has_sidedness,
            has_separate_uvs: self.has_separate_uvs,
            authored_tangents,
            lods: Vec::new(),
        })
    }
}

fn compact(source: &MeshPrimitive, indices: &[u32]) -> (MeshPrimitive, Vec<usize>) {
    let mut map = vec![u32::MAX; source.vertices.len()];
    let mut order = Vec::new();
    let mut remap = |index: usize| {
        let slot = &mut map[index];
        if *slot == u32::MAX {
            *slot = order.len() as u32;
            order.push(index);
        }
        *slot
    };
    let indices = indices.iter().map(|&index| remap(index as usize)).collect();
    // Keep the original bounds and normalization even when simplification omits an extreme.
    let mut extremes = [[0; 2]; 3];
    for (index, vertex) in source.vertices.iter().enumerate() {
        for (axis, [min, max]) in extremes.iter_mut().enumerate() {
            if vertex.position[axis] < source.vertices[*min].position[axis] {
                *min = index;
            }
            if vertex.position[axis] > source.vertices[*max].position[axis] {
                *max = index;
            }
        }
    }
    for index in extremes.into_iter().flatten() {
        remap(index);
    }
    let primitive = MeshPrimitive {
        vertices: order
            .iter()
            .map(|&source_index| source.vertices[source_index])
            .collect(),
        indices,
        material: source.material,
        sidedness: source.sidedness,
        uv_sets: source.uv_sets.as_ref().map(|sets| MeshUvSets {
            bindings: sets.bindings,
            additional: sets
                .additional
                .iter()
                .map(|channel| {
                    order
                        .iter()
                        .map(|&source_index| channel[source_index])
                        .collect()
                })
                .collect(),
        }),
    };
    (primitive, order)
}

#[cfg(test)]
mod tests {
    use crate::{Asset, AssetId, AssetKind, encode};

    use super::*;

    #[test]
    fn mesh_lods_round_trip_with_materials_and_reject_malformed_payloads() -> Result<()> {
        let mesh = Mesh::decode(&Asset::decode(include_bytes!(
            "../../../../projects/showcase/assets/mesh/lod-panel.zasset"
        ))?)?;
        let id = AssetId::parse("mesh/lod-test")?;
        let decode = |payload: &[u8], version| {
            Mesh::decode(&Asset::decode(&encode(
                &id,
                AssetKind::Mesh,
                version,
                &[],
                payload,
            )?)?)
        };
        let payload = mesh.encode_payload();
        assert_eq!(mesh.schema_version(), Mesh::LOD_SCHEMA_VERSION);
        assert_eq!(decode(&payload, mesh.schema_version())?, mesh);
        assert!(mesh.lods().len() >= 2);

        for index in 0..mesh.lods().len() {
            let variant = mesh.lod_variant(index).unwrap();
            assert_eq!(variant.bounds(), mesh.bounds());
            assert_eq!(variant.imported_materials(), mesh.imported_materials());
            assert_eq!(
                decode(&variant.encode_payload(), variant.schema_version())?,
                variant,
            );
            let base = &mesh.primitives()[0];
            let compact = &variant.primitives()[0];
            let base_uvs = base.uv_sets.as_ref().unwrap();
            let compact_uvs = compact.uv_sets.as_ref().unwrap();
            for (&before, &after) in mesh.lods()[index].indices[0].iter().zip(&compact.indices) {
                assert_eq!(
                    base.vertices[before as usize],
                    compact.vertices[after as usize]
                );
                assert_eq!(
                    base_uvs.additional[0][before as usize],
                    compact_uvs.additional[0][after as usize]
                );
            }
        }

        let version = mesh.schema_version();
        let sections = payload.len() - validated_bytes(mesh.primitives(), mesh.lods())? + 2;
        assert!(decode(&payload[..payload.len() - 1], version).is_err());
        let mut malformed = payload.clone();
        malformed[sections] = MAX_MESH_LODS as u8 + 1;
        assert!(decode(&malformed, version).is_err());
        let error = sections + 1;
        let first_index = error + 2 * size_of::<u32>();
        malformed = payload.clone();
        malformed[error..error + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(decode(&malformed, version).is_err());
        malformed = payload;
        malformed[first_index..first_index + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&malformed, version).is_err());
        Ok(())
    }

    #[test]
    fn authored_tangents_follow_lod_vertex_compaction() -> Result<()> {
        let legacy = Asset::decode(include_bytes!(
            "../../../../projects/showcase/assets/mesh/lod-panel.zasset"
        ))?;
        let mesh = Mesh::decode(&legacy)?;
        assert_eq!(mesh.encode_payload(), legacy.payload);
        let channels = mesh
            .primitives()
            .iter()
            .map(|primitive| {
                Some(
                    (0..primitive.vertices.len())
                        .map(|i| {
                            let angle = i as f32 * 0.01;
                            [angle.cos(), angle.sin(), 0.0, -1.0]
                        })
                        .collect(),
                )
            })
            .collect();
        let mesh = mesh.with_authored_tangents(channels)?;
        let decode = |mesh: &Mesh| {
            let bytes = encode(
                &legacy.id,
                AssetKind::Mesh,
                mesh.schema_version(),
                &legacy.dependencies,
                &mesh.encode_payload(),
            )?;
            Mesh::decode(&Asset::decode(&bytes)?)
        };
        assert_eq!(mesh.schema_version(), Mesh::LOD_SCHEMA_VERSION);
        let payload = mesh.encode_payload();
        assert_eq!(
            &payload[..2],
            &Mesh::AUTHORED_TANGENTS_SCHEMA_VERSION.to_le_bytes()
        );
        assert_eq!(&payload[2..4], &legacy.payload[..2]);
        assert_eq!(decode(&mesh)?, mesh);
        for (index, level) in mesh.lods().iter().enumerate() {
            let variant = mesh.lod_variant(index).unwrap();
            assert_eq!(
                variant.schema_version(),
                Mesh::AUTHORED_TANGENTS_SCHEMA_VERSION
            );
            assert_eq!(decode(&variant)?, variant);
            for (primitive, compact) in variant.primitives().iter().enumerate() {
                let source_channel = mesh.authored_tangents(primitive).unwrap();
                let compact_channel = variant.authored_tangents(primitive).unwrap();
                assert_eq!(compact_channel.len(), compact.vertices.len());
                for (&before, &after) in level.indices[primitive].iter().zip(&compact.indices) {
                    assert_eq!(
                        source_channel[before as usize],
                        compact_channel[after as usize]
                    );
                }
                for (&vertex, channel) in compact.vertices.iter().zip(compact_channel) {
                    let source = source_channel
                        .iter()
                        .position(|tangent| tangent == channel)
                        .unwrap();
                    assert_eq!(vertex, mesh.primitives()[primitive].vertices[source]);
                }
            }
        }
        Ok(())
    }
}
