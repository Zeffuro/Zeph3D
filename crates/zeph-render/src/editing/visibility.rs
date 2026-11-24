use std::mem;

use anyhow::{Context, Result, bail, ensure};

use super::Change;
use crate::{Geometry, Project, VisibilityTransparency, scene_visibility};

pub(super) fn set_materials(project: &mut Project, scene: &str, cooked: bool) -> Result<Change> {
    let index = project.scene_index(Some(scene))?;
    let target = &mut project.scenes[index];
    let Geometry::MeshVisibility(grid) = &mut target.geometry else {
        bail!("scene {scene:?} has no indexed mesh");
    };
    ensure!(
        cooked || grid.additional_meshes.is_empty(),
        "mixed mesh visibility requires cooked materials"
    );
    ensure!(
        cooked || target.hdr.is_none(),
        "disable HDR lighting before disabling cooked materials"
    );
    if cooked && grid.additional_meshes.is_empty() {
        let mesh = project
            .mesh_ids
            .get(&grid.mesh)
            .context("visibility mesh is not loaded")?;
        scene_visibility::validate_mesh(&project.meshes[*mesh as usize], grid.instance_count())?;
    }
    Ok(Change::VisibilityMaterials(
        index,
        mem::replace(&mut grid.cooked_materials, cooked),
    ))
}

pub(super) fn set_transparency(
    project: &mut Project,
    scene: &str,
    mode: VisibilityTransparency,
) -> Result<Change> {
    let index = project.scene_index(Some(scene))?;
    let Geometry::MeshVisibility(grid) = &mut project.scenes[index].geometry else {
        bail!("scene {scene:?} has no indexed mesh");
    };
    ensure!(
        grid.cooked_materials,
        "enable cooked materials to change indexed transparency"
    );
    Ok(Change::VisibilityTransparency(
        index,
        mem::replace(&mut grid.transparency, mode),
    ))
}
