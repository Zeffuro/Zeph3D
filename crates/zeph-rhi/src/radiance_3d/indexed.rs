use std::{collections::HashSet, ops::Range};

use anyhow::{Context, Result, ensure};

use crate::{
    AlphaMode, ResidentVisibilityInstances, VisibilityBasis, VisibilityInstance,
    VisibilityMaterialVertex, VisibilityMesh,
    radiance_geometry::{RadianceTriangle, RadianceVertex},
};

use super::{
    MAX_TRANSPORT_TRIANGLES, MaterialTriangle, TextureSample,
    geometry::{Receiver, ReceiverKeys, receiver},
};

const MAX_CORNERS: usize = 32_768;
const EMPTY: u32 = u32::MAX;
const ENTRY_WORDS: usize = 8;

#[derive(Clone, Debug)]
pub struct IndexedSurface {
    pub indices: Range<u32>,
    pub alpha: AlphaMode,
    pub solid: bool,
    pub mask: Option<TextureSample>,
    pub emissive: Option<TextureSample>,
}

type Key = [u32; 5];

pub(super) struct Corner {
    key: Key,
    position: [f32; 3],
    normal: [f32; 3],
    back: bool,
}

pub(super) struct MappedGeometry {
    pub triangles: Vec<MaterialTriangle>,
    pub receivers: Vec<Corner>,
}

pub(super) fn prepare(
    mesh: &VisibilityMesh,
    residents: &ResidentVisibilityInstances,
    surfaces: &[IndexedSurface],
    flat_triangles: usize,
) -> Result<MappedGeometry> {
    if let Some(indices) = mesh.wide_indices() {
        prepare_indices(mesh, indices, residents, surfaces, flat_triangles)
    } else {
        prepare_indices(
            mesh,
            mesh.all_indices(),
            residents,
            surfaces,
            flat_triangles,
        )
    }
}

fn prepare_indices<I: Copy + Into<u32>>(
    mesh: &VisibilityMesh,
    indices: &[I],
    residents: &ResidentVisibilityInstances,
    surfaces: &[IndexedSurface],
    flat_triangles: usize,
) -> Result<MappedGeometry> {
    let vertex_count = mesh
        .material_vertex_count()
        .context("indexed radiance needs material vertices")?;
    let mut read = mesh
        .material_vertex_reader()
        .expect("checked material stream");
    let draw_ends = mesh.draw_group_ends();
    let instance_ends = residents.group_ends();
    ensure!(
        draw_ends.len() == instance_ends.len()
            && draw_ends
                .last()
                .is_none_or(|&end| end as usize == surfaces.len())
            && instance_ends
                .last()
                .is_none_or(|&end| end as usize == residents.len()),
        "indexed radiance draws and instances need the same groups"
    );
    let mut output = MappedGeometry {
        triangles: Vec::new(),
        receivers: Vec::new(),
    };
    let mut seen = HashSet::new();
    for (draw, surface) in surfaces.iter().enumerate() {
        if surface.alpha == AlphaMode::Blend {
            continue;
        }
        let group = mesh.draw_group(draw);
        let start = group
            .checked_sub(1)
            .map_or(0, |prev| instance_ends[prev] as usize);
        let end = instance_ends
            .get(group)
            .map_or(residents.len(), |&end| end as usize);
        let levels = 1 + mesh.lod_errors_for_group(group).len();
        for tier in 0..levels {
            let range = mesh
                .checked_lod_index_range(tier, draw, surface.indices.clone())
                .context("indexed radiance range has no mesh detail level")?;
            let source = indices
                .get(range.start as usize..range.end as usize)
                .context("indexed radiance range is outside the mesh indices")?;
            ensure!(
                !source.is_empty() && source.len().is_multiple_of(3),
                "expected indexed radiance triangles"
            );
            for slot in (start..end).filter(|&slot| residents.slot_active(slot)) {
                let instance = residents.instance(slot);
                let basis = residents.basis(slot);
                if tier == 0 {
                    ensure!(
                        flat_triangles + output.triangles.len() + source.len() / 3
                            <= MAX_TRANSPORT_TRIANGLES,
                        "3D radiance exceeds its {MAX_TRANSPORT_TRIANGLES}-triangle budget"
                    );
                }
                for triangle in source.as_chunks::<3>().0 {
                    let ids = triangle.map(Into::into);
                    ensure!(
                        ids.iter().all(|&id| (id as usize) < vertex_count),
                        "invalid indexed radiance vertex"
                    );
                    let vertices = ids.map(|id| read(id as usize));
                    let corners = vertices.map(|vertex| vertex_in_world(vertex, instance, basis));
                    if tier == 0 {
                        output.triangles.push(MaterialTriangle {
                            triangle: RadianceTriangle {
                                vertices: corners,
                                material: None,
                                alpha: surface.alpha,
                                double_sided: surface.solid || vertices[0].surface[3] != 1.0,
                            },
                            emissive_uvs: vertices.map(|vertex| {
                                [
                                    vertex.occlusion_emissive_uv[2],
                                    vertex.occlusion_emissive_uv[3],
                                ]
                            }),
                            alpha_cutoff: vertices[0].surface[2],
                            mask: surface.mask,
                            emissive: surface.emissive,
                        });
                    }
                    for ((id, vertex), corner) in ids.into_iter().zip(vertices).zip(corners) {
                        let key = if basis.is_some() {
                            basis_key(slot, id)
                        } else {
                            key(instance.center_half_size, id)
                        };
                        if seen.insert(key) {
                            ensure!(
                                seen.len() <= MAX_CORNERS,
                                "3D radiance indexed receiver lookup budget exceeded"
                            );
                            output.receivers.push(Corner {
                                key,
                                position: corner.position,
                                normal: corner.normal,
                                back: vertex.surface[3] == 2.0,
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(output)
}

fn vertex_in_world(
    vertex: &VisibilityMaterialVertex,
    instance: &VisibilityInstance,
    basis: Option<&VisibilityBasis>,
) -> RadianceVertex {
    let [x, y, z, _] = vertex.normal_roughness;
    let [r, g, b, _] = vertex.emissive_occlusion;
    RadianceVertex {
        position: instance.world_position(vertex.position, basis),
        normal: basis.map_or([x, y, z], |basis| basis.normal([x, y, z])),
        color: std::array::from_fn(|lane| vertex.color[lane] * instance.color[lane]),
        emissive: [r, g, b],
        uv: vertex.uv,
    }
}

fn basis_key(slot: usize, vertex: u32) -> Key {
    [f32::INFINITY.to_bits(), slot as u32, 0, 0, vertex]
}

fn key(center: [f32; 4], vertex: u32) -> Key {
    let [x, y, z, scale] = center.map(|value| if value == 0.0 { 0 } else { value.to_bits() });
    [x, y, z, scale, vertex]
}

fn hash(key: Key) -> u32 {
    let hash = key.into_iter().fold(0x9e3779b9u32, |hash, word| {
        (hash ^ word).wrapping_mul(0x85ebca6b)
    });
    hash ^ (hash >> 16)
}

pub(super) fn lookup(
    corners: &[Corner],
    receivers: &mut Vec<Receiver>,
    map: &mut Vec<u32>,
    keys: &mut ReceiverKeys,
) -> Result<Vec<u32>> {
    if corners.is_empty() {
        return Ok(Vec::new());
    }
    let capacity = (2 * corners.len()).next_power_of_two();
    let mask = capacity - 1;
    let mut words = vec![EMPTY; capacity * ENTRY_WORDS];
    let mut longest = 0;
    for corner in corners {
        let mut slot = hash(corner.key) as usize & mask;
        let mut probes = 1;
        while words[slot * ENTRY_WORDS + 4] != EMPTY {
            slot = (slot + 1) & mask;
            probes += 1;
        }
        longest = longest.max(probes);
        let entry = slot * ENTRY_WORDS;
        words[entry..entry + 5].copy_from_slice(&corner.key);
        words[entry + 5] = u32::try_from(map.len())?;
        map.push(receiver(receivers, keys, corner.position, corner.normal)?);
        map.push(if corner.back {
            receiver(
                receivers,
                keys,
                corner.position,
                corner.normal.map(|lane| -lane),
            )?
        } else {
            EMPTY
        });
    }
    let offset = u32::try_from(map.len())?;
    words.extend([offset, mask as u32, longest, 0]);
    Ok(words)
}

#[cfg(test)]
mod tests;
