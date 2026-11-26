use anyhow::Result;
use meshopt::{SimplifyOptions, VertexDataAdapter, simplify_with_attributes_and_locks};
use zeph_asset::{Mesh, MeshLod, MeshPrimitive};

const DIVISORS: [usize; 3] = [2, 4, 8];

pub(super) fn generate(mesh: Mesh) -> Result<Mesh> {
    let bounds = mesh.bounds();
    let diameter = (0..3)
        .map(|axis| bounds.max[axis] - bounds.min[axis])
        .fold(0.0, f32::max);
    let mut levels = DIVISORS.map(|divisor| MeshLod {
        error: diameter * divisor as f32 / 1024.0,
        indices: Vec::with_capacity(mesh.primitives().len()),
    });
    for (index, primitive) in mesh.primitives().iter().enumerate() {
        simplify(
            primitive,
            mesh.authored_tangents(index),
            &mut levels,
            diameter * 0.035,
        )?;
    }
    let mut previous: usize = mesh.primitives().iter().map(|p| p.indices.len()).sum();
    let mut error: f32 = 0.0;
    let levels = levels
        .into_iter()
        .filter_map(|mut level| {
            let count = level.indices.iter().map(Vec::len).sum();
            let reduced = count < previous;
            if reduced {
                previous = count;
                error = error.max(level.error);
                level.error = error;
            }
            reduced.then_some(level)
        })
        .collect();
    mesh.with_lods(levels)
}

fn simplify(
    primitive: &MeshPrimitive,
    tangents: Option<&[[f32; 4]]>,
    levels: &mut [MeshLod; 3],
    error_limit: f32,
) -> Result<()> {
    let positions: Vec<_> = primitive
        .vertices
        .iter()
        .map(|vertex| vertex.position)
        .collect();
    let positions = VertexDataAdapter::new(meshopt::typed_to_bytes(&positions), 12, 0)?;
    let extra_uvs = primitive
        .uv_sets
        .as_ref()
        .map_or(&[][..], |uv| uv.additional.as_slice());
    let mut weights = vec![0.12, 0.12, 0.12, 0.25, 0.25, 0.15, 0.15, 0.15, 0.15];
    weights.resize(weights.len() + extra_uvs.len() * 2, 0.25);
    if tangents.is_some() {
        weights.extend([0.12, 0.12, 0.12, 0.25]);
    }
    let mut attributes = Vec::with_capacity(weights.len() * primitive.vertices.len());
    for (index, vertex) in primitive.vertices.iter().enumerate() {
        attributes.extend(vertex.normal);
        attributes.extend(vertex.uv);
        attributes.extend(vertex.color);
        for channel in extra_uvs {
            attributes.extend(channel[index]);
        }
        if let Some(tangents) = tangents {
            attributes.extend(tangents[index]);
        }
    }
    let locks = vec![false; primitive.vertices.len()];
    let mut indices = primitive.indices.clone();
    let mut error = 0.0;
    for (level, ratio) in levels.iter_mut().zip(DIVISORS) {
        let desired = (primitive.indices.len() / 3 / ratio).max(1) * 3;
        if desired < indices.len() {
            let mut candidate_error = 0.0;
            let mut candidate = simplify_with_attributes_and_locks(
                &primitive.indices,
                &positions,
                &attributes,
                &weights,
                weights.len() * size_of::<f32>(),
                &locks,
                desired,
                error_limit,
                SimplifyOptions::LockBorder | SimplifyOptions::ErrorAbsolute,
                Some(&mut candidate_error),
            );
            if candidate_error.is_finite()
                && !candidate.is_empty()
                && candidate.len() < indices.len()
            {
                meshopt::optimize_vertex_cache_in_place(&mut candidate, primitive.vertices.len());
                indices = candidate;
                error = candidate_error;
            }
        }
        level.indices.push(indices.clone());
        level.error = level.error.max(error);
    }
    Ok(())
}
