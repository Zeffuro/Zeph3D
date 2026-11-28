use std::collections::{HashMap, hash_map::Entry};

use anyhow::{Result, ensure};
use glam::Vec3;
use zeph_asset::{ImportedAlphaMode, Mesh};
use zeph_rhi::{
    MAX_INDEXED_BLEND_INSTANCES, MAX_VERTICES, VisibilityMaterialVertex, VisibilityMesh,
};

use crate::{
    Project, material_detail,
    material_library::SurfaceMaterial,
    materials::mesh_normalization,
    presenter::{SurfaceKind, SurfaceRange},
};

use super::BatchGeometry;

pub(crate) fn validate_mesh(mesh: &Mesh, instance_count: usize) -> Result<()> {
    ensure!(
        index_count(mesh) <= MAX_VERTICES,
        "indexed material mesh exceeds the {MAX_VERTICES} index limit"
    );
    ensure!(
        instance_count.saturating_mul(blend_primitive_count(mesh)) <= MAX_INDEXED_BLEND_INSTANCES,
        "indexed blend batch exceeds the {MAX_INDEXED_BLEND_INSTANCES} instance-range limit"
    );
    Ok(())
}

pub(super) fn index_count(mesh: &Mesh) -> usize {
    mesh.primitives()
        .iter()
        .map(|part| part.indices.len())
        .sum()
}

pub(super) fn blend_primitive_count(mesh: &Mesh) -> usize {
    mesh.imported_materials().map_or(0, |imported| {
        imported
            .primitive_materials
            .iter()
            .flatten()
            .filter(|&&slot| {
                imported.materials[usize::from(slot)].alpha_mode == ImportedAlphaMode::Blend
            })
            .count()
    })
}

pub(super) fn geometry(
    project: &Project,
    index: usize,
    instance_count: usize,
) -> Result<BatchGeometry> {
    let mesh = &project.meshes[index];
    validate_mesh(mesh, instance_count)?;
    let imported = mesh.imported_materials();
    let (center, scale) = mesh_normalization(mesh);
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut materials = Vec::new();
    let mut ranges = Vec::new();
    for (part, primitive) in mesh.primitives().iter().enumerate() {
        let surface = imported
            .and_then(|data| {
                data.primitive_materials[part]
                    .map(|slot| SurfaceMaterial::imported(&data.materials[usize::from(slot)]))
            })
            .unwrap_or_else(|| SurfaceMaterial::constant(primitive.material));
        let material = &surface.definition;
        let tangents = material
            .uses_normal_map()
            .then(|| project.imported_tangents(index));
        let [red, green, blue] = material.base_color;
        let color = [red, green, blue, material.opacity];
        let [red, green, blue] = material.emissive;
        let emissive_occlusion = [red, green, blue, material.occlusion_strength];
        let parameters = [
            material.metallic,
            material.normal_scale,
            material.alpha_cutoff,
            primitive.sidedness as u8 as f32,
        ];
        let start = indices.len();
        let mut corners = HashMap::new();
        for (corner, &vertex) in primitive.indices.iter().enumerate() {
            let tangent = tangents.map_or([0.0; 4], |tangents| tangents[start + corner]);
            let index = match corners.entry((vertex, tangent.map(f32::to_bits))) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => {
                    let index = u16::try_from(vertices.len())?;
                    let source = &primitive.vertices[vertex as usize];
                    let position = (Vec3::from_array(source.position) - center) * (scale * 0.75);
                    let normal = Vec3::from_array(source.normal).normalize_or_zero();
                    let coords =
                        material_detail::coordinates(vertex, source.uv, primitive.uv_sets.as_ref());
                    let [mu, mv] = coords.metallic_roughness;
                    let [nu, nv] = coords.normal;
                    let [ou, ov] = coords.occlusion;
                    let [eu, ev] = coords.emissive;
                    vertices.push(VisibilityMaterialVertex {
                        position: position.to_array(),
                        color: std::array::from_fn(|i| source.color[i] * color[i]),
                        uv: source.uv,
                        normal_roughness: normal.extend(1.0 + material.roughness).to_array(),
                        tangent,
                        emissive_occlusion,
                        surface: parameters,
                        metal_normal_uv: [mu, mv, nu, nv],
                        occlusion_emissive_uv: [ou, ov, eu, ev],
                    });
                    *entry.insert(index)
                }
            };
            indices.push(index);
        }
        ranges.push(SurfaceRange {
            start: start as u32,
            end: indices.len() as u32,
            kind: SurfaceKind::Material(materials.len()),
            separate_uvs: true,
            indexed_solid: false,
        });
        materials.push(surface);
    }
    Ok(BatchGeometry {
        mesh: VisibilityMesh::new_textured(vertices, indices)?,
        materials,
        ranges,
    })
}
