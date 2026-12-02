use std::collections::HashMap;

use anyhow::Result;
use zeph_scene::{EntityId, StaticTransformEdit};

use crate::{CameraMotion, EntityScene, EntityTransform, Project, Scene, presenter::source_id};

use super::{
    AuthoredIndexed, Foliage, GeometryReuse, scene_foliage,
    singleton::{Singleton, SingletonUpdate},
};
use crate::presenter::SceneRenderer;

#[cfg(test)]
mod tests;

pub(in crate::presenter) struct Deformation {
    entity_count: usize,
    roots: Vec<Root>,
    poses: StaticTransformEdit,
    foliage: HashMap<EntityId, Foliage>,
    singleton: Option<Singleton>,
}

#[expect(
    clippy::large_enum_variant,
    reason = "Keep the singleton payload inline during repeated viewport transforms"
)]
enum Update {
    Singleton(SingletonUpdate),
    Repack(Box<AuthoredIndexed>),
}

struct Root {
    index: usize,
    id: String,
    parent: Option<String>,
    transform: EntityTransform,
}

impl SceneRenderer {
    /// Begin from the settled Edit renderer before changing the selected roots' transforms.
    pub fn begin_indexed_deformation(&mut self, project: &Project, roots: &[&str]) -> Result<bool> {
        zeph_profile::scope!("Prepare indexed deformation");
        self.end_indexed_deformation();
        let Some((_, scene)) = self.deformation_scene(project) else {
            return Ok(false);
        };
        let (Some(authored), Some(runtime)) = (&self.authored_geometry, &self.runtime) else {
            return Ok(false);
        };
        if roots.is_empty() || authored.entities().count() != scene.entities.len() {
            return Ok(false);
        }
        let ids: HashMap<_, _> = authored.entities().map(|(id, name)| (name, id)).collect();
        let indices: HashMap<_, _> = scene
            .entities
            .iter()
            .enumerate()
            .map(|(index, entity)| (entity.id.as_str(), index))
            .collect();
        let mut selected = Vec::with_capacity(roots.len());
        let mut poses = Vec::with_capacity(roots.len());
        for &root in roots {
            let (Some(&index), Some(&id)) = (indices.get(root), ids.get(root)) else {
                return Ok(false);
            };
            let entity = &scene.entities[index];
            selected.push(Root {
                index,
                id: root.to_owned(),
                parent: entity.parent.clone(),
                transform: entity.transform,
            });
            poses.push((id, entity.transform.local()));
        }
        let Some(poses) = runtime.prepare_static_transform_edit(&poses) else {
            return Ok(false);
        };
        let singleton = if let Some(draw) = poses.single_draw() {
            let previous = self
                .authored_indexed
                .as_ref()
                .expect("checked indexed batch");
            runtime.with_render_world(|world| {
                Singleton::new(previous, draw, world.instances()[draw])
            })?
        } else {
            None
        };
        let foliage = scene_foliage(scene)
            .into_iter()
            .filter_map(|(name, foliage)| Some((*ids.get(name)?, foliage)))
            .collect();
        self.indexed_deformation = Some(Deformation {
            entity_count: scene.entities.len(),
            roots: selected,
            poses,
            foliage,
            singleton,
        });
        Ok(true)
    }

    /// Apply accepted root transforms from the same serial Edit transaction.
    /// Rebuild the preview if the retained update is rejected or fails.
    pub fn update_indexed_deformation(&mut self, project: &Project) -> Result<bool> {
        zeph_profile::scope!("Update indexed deformation");
        let Some((definition, scene)) = self.deformation_scene(project) else {
            return Ok(false);
        };
        let Some(edit) = &mut self.indexed_deformation else {
            return Ok(false);
        };
        if scene.entities.len() != edit.entity_count {
            return Ok(false);
        }
        let mut locals = Vec::with_capacity(edit.roots.len());
        let mut changed = false;
        for root in &edit.roots {
            let entity = &scene.entities[root.index];
            if entity.id != root.id || entity.parent != root.parent {
                return Ok(false);
            }
            locals.push(entity.transform.local());
            changed |= transform_bits(entity.transform) != transform_bits(root.transform);
        }
        if !changed {
            return Ok(true);
        }
        if !project.uses_authored_indexed(self.scene, scene)? {
            return Ok(false);
        }
        let Some(runtime) = &mut self.runtime else {
            return Ok(false);
        };
        let previous = self
            .authored_indexed
            .as_ref()
            .expect("checked indexed batch");
        let Some(next) = runtime.edit_static_transforms(&mut edit.poses, &locals, |instances| {
            if let Some(singleton) = &edit.singleton
                && let Some(update) = singleton.prepare(
                    previous,
                    project,
                    &self.surfaces.materials,
                    definition.source_mesh_coordinates,
                    instances,
                )?
            {
                return Ok(Update::Singleton(update));
            }
            let mut next = AuthoredIndexed::new(
                project,
                &self.surfaces.materials,
                instances,
                definition.source_mesh_coordinates,
                GeometryReuse::Retain(Some(previous)),
                |id| edit.foliage.get(&id).copied().unwrap_or_default(),
            )?;
            next.set_camera_distance_filter(previous.instances.has_camera_distances());
            if let Some(elapsed) = previous.wind.elapsed() {
                next.sample_wind(elapsed)?;
            }
            Ok(Update::Repack(Box::new(next)))
        })?
        else {
            return Ok(false);
        };
        let batch = self
            .authored_indexed
            .as_mut()
            .expect("checked indexed batch");
        match next {
            Update::Singleton(update) => edit.singleton.as_mut().unwrap().apply(batch, update),
            Update::Repack(next) => {
                *batch = *next;
                edit.singleton = None;
            }
        }
        if let Some(lighting) = &mut self.lighting {
            lighting.set_indexed_caster_bounds(batch.caster_bounds());
        }
        for root in &mut edit.roots {
            root.transform = scene.entities[root.index].transform;
        }
        self.invalidate_pick_frame();
        Ok(true)
    }

    pub fn end_indexed_deformation(&mut self) {
        self.indexed_deformation = None;
    }

    fn deformation_scene<'a>(&self, project: &'a Project) -> Option<(&'a Scene, &'a EntityScene)> {
        let definition = project.scenes.get(self.scene)?;
        let batch = self.authored_indexed.as_ref()?;
        if self.indexed_deformation_scene.as_deref() != Some(definition.id.as_str())
            || !batch.bake.as_ref()?.matches(
                source_id(&project.motion_source),
                definition.source_mesh_coordinates,
            )
            || batch.translation.is_some()
            || self.terrain.is_some()
            || self.decals.is_some()
            || self.board_view.is_some()
            || self.duel.is_some()
            || self.particles.is_some()
            || self.runtime_ui.is_some()
            || definition.effective_runtime_ui().is_some()
            || definition.cameras.views.iter().any(|camera| {
                matches!(
                    definition.cameras.motion(&camera.id),
                    Some(CameraMotion::Follow(_))
                )
            })
        {
            return None;
        }
        Some((definition, definition.entities()?))
    }
}

fn transform_bits(transform: EntityTransform) -> [[u32; 3]; 3] {
    [
        transform.translation,
        transform.rotation_degrees,
        transform.scale,
    ]
    .map(|values| values.map(f32::to_bits))
}
