use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use glam::{DQuat, DVec3, Mat4, Vec3};

use crate::{
    Entity, EntityScene, EntityVisual, Project, animation_machine_runtime,
    entity_scene::world_matrix,
    geometry::CUBE_CORNERS,
    skinned::{SkinSample, SkinnedGeometry},
};

use super::mesh_coordinates;

#[cfg(test)]
mod tests;

impl EntityScene {
    pub fn character_fit_visuals(&self, actor: &str) -> Result<Vec<&Entity>> {
        let actor = entity_index(self, actor)?;
        let (order, parents) = self.layout()?;
        let mut in_branch = vec![false; self.entities.len()];
        let mut visual_for = self.visual_resolver();
        let mut visuals = Vec::new();
        for index in order {
            in_branch[index] = index == actor || parents[index].is_some_and(|p| in_branch[p]);
            let entity = &self.entities[index];
            if in_branch[index]
                && matches!(
                    visual_for(entity),
                    Some(
                        EntityVisual::Cube
                            | EntityVisual::Mesh { .. }
                            | EntityVisual::Skinned { .. }
                    )
                )
            {
                visuals.push(entity);
            }
        }
        Ok(visuals)
    }
}

impl Project {
    /// Returns the visual's bottom relative to the actor origin and height along world Y.
    pub fn character_visual_fit_in_branch(
        &self,
        scene: &str,
        actor: &str,
        visual: &str,
    ) -> Result<(f32, f32)> {
        self.character_visual_fit_in_branch_at(scene, actor, visual, Duration::ZERO)
    }

    /// Fits ordinary skinned playback at the authored cursor time. State machines start in their initial state.
    pub fn character_visual_fit_in_branch_at(
        &self,
        scene: &str,
        actor: &str,
        visual: &str,
        elapsed: Duration,
    ) -> Result<(f32, f32)> {
        let definition = &self.scenes[self.scene_index(Some(scene))?];
        let scene = definition
            .entities()
            .context("scene has no entity hierarchy")?;
        let actor_index = entity_index(scene, actor)?;
        let visual_index = entity_index(scene, visual)?;
        let (_, parents) = scene.layout()?;
        let (world, relative_y) = branch_transform(scene, &parents, actor_index, visual_index)
            .with_context(|| format!("fit {visual:?} in the branch of {actor:?}"))?;
        let entity = &scene.entities[visual_index];
        let visual =
            scene.visual_resolver()(entity).context("The entity has no assigned visual")?;
        let world_y = world_y_axis(world);
        let offset = DVec3::from_array(entity.components.visual_offset().map(f64::from));
        let origin_y = relative_y + world_y.dot(offset);
        let yaw = f64::from(visual.yaw_degrees(entity)).to_radians();
        let world_y = if yaw == 0.0 {
            world_y
        } else {
            DQuat::from_rotation_y(-yaw) * world_y
        };
        let (bottom, top) = match visual {
            EntityVisual::Cube => projected_range(world_y, CUBE_CORNERS),
            EntityVisual::Mesh { asset, .. } => {
                let index = self
                    .mesh_ids
                    .get(asset)
                    .with_context(|| format!("missing asset {asset}"))?;
                let mesh = &self.meshes[*index as usize];
                let (center, scale) = mesh_coordinates(mesh, definition.source_mesh_coordinates);
                let positions = mesh.primitives().iter().flat_map(|primitive| {
                    primitive.indices.iter().map(|&index| {
                        let point = Vec3::from_array(primitive.vertices[index as usize].position);
                        ((point - center) * scale).to_array()
                    })
                });
                projected_range(world_y, positions)
            }
            EntityVisual::Skinned {
                asset, playback, ..
            } => {
                let skin = self.load_animation_asset(asset)?;
                playback.validate_clips(asset, &skin)?;
                let sample = match self.animation_machine(entity)? {
                    Some(machine) => SkinSample::Machine(
                        animation_machine_runtime::resolve(&skin, &machine)?.pose(),
                        None,
                    ),
                    None => SkinSample::Playback(*playback, elapsed.as_secs_f64()),
                };
                let mut geometry = SkinnedGeometry::default();
                let (vertices, _) = geometry.sample(&skin, sample, false)?;
                let positions = skin
                    .indices()
                    .iter()
                    .map(|&index| vertices[index as usize].position);
                projected_range(world_y, positions)
            }
            EntityVisual::Sprite { .. } => bail!("The visual has no capsule fit geometry"),
        }?;
        let height = (top - bottom) as f32;
        let bottom = (bottom + origin_y) as f32;
        ensure!(
            bottom.is_finite() && ((top + origin_y) as f32).is_finite() && height.is_finite(),
            "The visual has a non-finite vertical extent"
        );
        ensure!(
            height >= 0.1,
            "The visual must have at least 0.1 units of vertical extent"
        );
        Ok((bottom, height))
    }
}

fn entity_index(scene: &EntityScene, id: &str) -> Result<usize> {
    scene
        .entities
        .iter()
        .position(|entity| entity.id == id)
        .with_context(|| format!("unknown entity {id:?} in this scene"))
}

fn branch_transform(
    scene: &EntityScene,
    parents: &[Option<usize>],
    actor: usize,
    visual: usize,
) -> Result<(Mat4, f64)> {
    let mut branch = Vec::new();
    let mut current = visual;
    while current != actor {
        branch.push(current);
        current = parents[current].context("The visual is outside the actor's branch")?;
    }
    let mut ancestry = vec![actor];
    while let Some(parent) = parents[current] {
        ancestry.push(parent);
        current = parent;
    }
    let mut world = Mat4::IDENTITY;
    for index in ancestry.into_iter().rev() {
        world = world_matrix(&scene.entities[index], Some(world))?;
    }
    // Accumulate the displacement from the actor before adding it to any world position.
    let mut relative_y = 0.0;
    for index in branch.into_iter().rev() {
        let entity = &scene.entities[index];
        relative_y += world_y_axis(world).dot(DVec3::from_array(
            entity.transform.translation.map(f64::from),
        ));
        world = world_matrix(entity, Some(world))?;
    }
    Ok((world, relative_y))
}

fn world_y_axis(world: Mat4) -> DVec3 {
    DVec3::from_array([world.x_axis.y, world.y_axis.y, world.z_axis.y].map(f64::from))
}

fn projected_range(
    world_y: DVec3,
    positions: impl IntoIterator<Item = [f32; 3]>,
) -> Result<(f64, f64)> {
    positions.into_iter().try_fold(
        (f64::INFINITY, f64::NEG_INFINITY),
        |(bottom, top), point| {
            let y = world_y.dot(DVec3::from_array(point.map(f64::from)));
            ensure!(y.is_finite(), "The visual has a non-finite vertical extent");
            Ok((bottom.min(y), top.max(y)))
        },
    )
}
