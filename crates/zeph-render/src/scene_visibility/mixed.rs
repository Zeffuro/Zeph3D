use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use zeph_rhi::{
    MAX_INDEXED_BLEND_INSTANCES, MAX_VERTICES, MAX_VISIBILITY_MESH_GROUPS,
    ResidentVisibilityInstances, VisibilityMesh,
};

use crate::{Project, presenter::SurfaceKind};

use super::{BatchGeometry, BatchMotion, MeshBatch, MeshGrid, materials};

pub(super) fn validate_grid(grid: &MeshGrid) -> Result<()> {
    let mesh_count = mesh_count(grid);
    ensure!(
        grid.cooked_materials,
        "mixed mesh visibility requires cooked materials"
    );
    ensure!(
        mesh_count <= MAX_VISIBILITY_MESH_GROUPS && mesh_count <= grid.instance_count(),
        "mixed mesh visibility supports up to {MAX_VISIBILITY_MESH_GROUPS} meshes and requires one grid cell per mesh"
    );
    ensure!(
        grid.mesh_ids().collect::<HashSet<_>>().len() == mesh_count,
        "mixed mesh visibility requires distinct mesh assets"
    );
    Ok(())
}

fn instance_counts(grid: &MeshGrid) -> impl Iterator<Item = usize> {
    let meshes = mesh_count(grid);
    let instances = grid.instance_count();
    (0..meshes).map(move |group| instances / meshes + usize::from(group < instances % meshes))
}

fn mesh_count(grid: &MeshGrid) -> usize {
    1 + grid.additional_meshes.len()
}

pub(crate) fn validate_meshes(project: &Project, grid: &MeshGrid) -> Result<()> {
    let mut indices = 0;
    let mut blend_ranges = 0;
    let mut has_lods = false;
    for (asset, count) in grid.mesh_ids().zip(instance_counts(grid)) {
        let (_, mesh) = mesh_at(project, asset)?;
        indices += materials::index_count(mesh);
        blend_ranges += count * materials::blend_primitive_count(mesh);
        has_lods |= !mesh.lods().is_empty();
    }
    ensure!(
        !grid.lods || has_lods,
        "mixed indexed LOD requires at least one mesh cooked with detail levels"
    );
    ensure!(
        indices <= MAX_VERTICES,
        "mixed mesh visibility exceeds the {MAX_VERTICES} index limit"
    );
    ensure!(
        blend_ranges <= MAX_INDEXED_BLEND_INSTANCES,
        "mixed mesh visibility exceeds the {MAX_INDEXED_BLEND_INSTANCES} blend instance-range limit"
    );
    Ok(())
}

fn mesh_at<'a>(
    project: &'a Project,
    asset: &zeph_asset::AssetId,
) -> Result<(usize, &'a zeph_asset::Mesh)> {
    let index = *project
        .mesh_ids
        .get(asset)
        .with_context(|| format!("visibility mesh {asset} is not loaded"))?
        as usize;
    Ok((index, &project.meshes[index]))
}

pub(super) fn batch(project: &Project, grid: &MeshGrid) -> Result<MeshBatch> {
    let mut parts = Vec::new();
    let mut materials = Vec::new();
    let mut ranges = Vec::new();
    let mut index_offset = 0;
    for (asset, count) in grid.mesh_ids().zip(instance_counts(grid)) {
        let (index, mesh) = mesh_at(project, asset)?;
        let part = BatchGeometry::new(
            project,
            index,
            count,
            true,
            grid.lods && !mesh.lods().is_empty(),
        )
        .with_context(|| format!("visibility mesh {asset}"))?;
        let material_offset = materials.len();
        let draw_counts = part.draw_counts();
        ranges.extend(part.ranges.into_iter().map(|mut range| {
            range.start += index_offset;
            range.end += index_offset;
            range.kind = SurfaceKind::Material(range.kind.material() + material_offset);
            range
        }));
        index_offset += part.mesh.indices().len() as u32;
        materials.extend(part.materials);
        parts.push((part.mesh, draw_counts));
    }
    let geometry = BatchGeometry {
        mesh: VisibilityMesh::new_grouped(parts)?,
        materials,
        ranges,
    };
    ensure!(
        !grid.lods || geometry.mesh.lod_level_count() > 1,
        "mixed indexed LOD requires at least one mesh cooked with detail levels"
    );

    let side = usize::from(grid.side);
    let center = (f32::from(grid.side) - 1.0) * 0.5;
    let mut groups = instance_counts(grid)
        .map(Vec::with_capacity)
        .collect::<Vec<_>>();
    let mut negative_slots = grid.translation_animation.map(|_| {
        instance_counts(grid)
            .map(Vec::with_capacity)
            .collect::<Vec<_>>()
    });
    let mesh_count = groups.len();
    for row in 0..side {
        // Rotate rows only when row-major assignment would repeat a row's mesh pattern.
        let shift = if side.is_multiple_of(mesh_count) {
            row
        } else {
            0
        };
        for column in 0..side {
            let group = (row * side + (column + shift) % side) % mesh_count;
            groups[group].push(grid.instance(center, row, column));
            if let Some(groups) = &mut negative_slots {
                groups[group].push(!(row + column).is_multiple_of(2));
            }
        }
    }
    let instances =
        ResidentVisibilityInstances::new_grouped(groups, grid.lods || negative_slots.is_some())?;
    let (instances, motion) =
        if let Some((animation, groups)) = grid.translation_animation.zip(negative_slots) {
            let (origin, motion) =
                BatchMotion::new(animation, &instances, groups.into_iter().flatten())?;
            (origin, Some(motion))
        } else {
            (instances, None)
        };
    Ok(MeshBatch {
        geometry,
        instances,
        motion,
    })
}

#[cfg(test)]
mod tests;
