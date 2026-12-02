use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};
use zeph_rhi::ResidentVisibilityInstances;
use zeph_scene::{EntityId, Runtime};

use crate::{EntityScene, EntityTransform, Project};

use super::{AuthoredIndexed, Bounds};
use crate::presenter::SceneRenderer;

#[cfg(test)]
mod tests;

pub(super) struct Translation {
    entity_count: usize,
    roots: Vec<Root>,
    nodes: Vec<Node>,
    static_bounds: Option<Bounds>,
    moves_light: bool,
}

struct Root {
    entity: usize,
    id: String,
    runtime: EntityId,
    node: usize,
    transform: EntityTransform,
}

struct Node {
    parent: Parent,
    world: Mat4,
    translation: Vec3,
    visual: Option<Placement>,
}

enum Parent {
    Fixed(Mat4),
    Moving(usize),
}

struct Placement {
    slot: usize,
    visual_offset: Vec3,
    geometry_center: Vec3,
    sway_extent: Vec3,
}

impl SceneRenderer {
    /// Begin a translation-only preview for the current authored Edit scene.
    pub fn begin_indexed_translation(&mut self, project: &Project, roots: &[&str]) -> Result<bool> {
        self.begin_indexed_translation_with(project, roots.iter().map(|&id| (id, None)))
    }

    /// Apply committed translations to a resident authored preview of the pre-edit scene.
    /// Only the specified roots' translations may differ. Rebuild the preview on error.
    pub fn apply_indexed_translation(
        &mut self,
        project: &Project,
        roots: &[(&str, EntityTransform)],
    ) -> Result<bool> {
        if !self.begin_indexed_translation_with(
            project,
            roots.iter().map(|&(id, transform)| (id, Some(transform))),
        )? {
            return Ok(false);
        }
        self.finish_indexed_translation(project)?;
        Ok(true)
    }

    fn begin_indexed_translation_with<'a>(
        &mut self,
        project: &Project,
        roots: impl ExactSizeIterator<Item = (&'a str, Option<EntityTransform>)>,
    ) -> Result<bool> {
        zeph_profile::scope!("Prepare indexed translation");
        let count = roots.len();
        if !self.allows_indexed_translation || self.indexed_deformation.is_some() || count == 0 {
            return Ok(false);
        }
        let Some(batch) = &mut self.authored_indexed else {
            return Ok(false);
        };
        let definition = project
            .scenes
            .get(self.scene)
            .context("indexed translation requires the current scene")?;
        let scene = definition
            .entities()
            .context("indexed translation requires the current authored scene")?;
        let authored = self.authored_geometry.as_ref().unwrap();
        let ids = authored.entities().map(|(id, name)| (name, id)).collect();
        let selected: HashMap<_, _> = roots.collect();
        ensure!(
            selected.len() == count,
            "indexed translation roots must be distinct"
        );
        let lights = definition.local_lights().unwrap_or_default();
        batch.begin_translation(
            scene,
            &ids,
            self.runtime.as_ref().unwrap(),
            &selected,
            |id| {
                lights.iter().any(|light| {
                    light.enabled
                        && light.intensity > 0.0
                        && light.attached_to.as_deref() == Some(id)
                })
            },
        )
    }

    /// Apply the accepted project translations to the resident preview.
    /// Returns true if the edit can change the resolved local lighting.
    pub fn update_indexed_translation(&mut self, project: &Project) -> Result<bool> {
        zeph_profile::scope!("Update indexed translation");
        let scene = project
            .scenes
            .get(self.scene)
            .and_then(|scene| scene.entities())
            .context("indexed translation requires the current authored scene")?;
        let batch = self
            .authored_indexed
            .as_mut()
            .context("indexed translation requires a resident scene")?;
        let changed = batch.update_translation(scene, self.runtime.as_mut().unwrap())?;
        let session = batch.translation.as_ref().unwrap();
        if changed
            && session.static_bounds.is_some()
            && let Some(lighting) = &mut self.lighting
        {
            lighting.set_indexed_caster_bounds(batch.caster_bounds());
        }
        Ok(changed && session.moves_light)
    }

    pub fn finish_indexed_translation(&mut self, project: &Project) -> Result<bool> {
        zeph_profile::scope!("Finish indexed translation");
        let lighting_changed = self.update_indexed_translation(project)?;
        let batch = self
            .authored_indexed
            .as_mut()
            .expect("indexed translation batch");
        if batch
            .translation
            .as_ref()
            .is_some_and(|session| session.static_bounds.is_some())
        {
            batch.wind.finish_translation(&mut batch.instances)?;
        }
        batch.translation = None;
        Ok(lighting_changed)
    }
}

impl AuthoredIndexed {
    fn begin_translation(
        &mut self,
        scene: &EntityScene,
        ids: &HashMap<&str, EntityId>,
        runtime: &Runtime,
        selected: &HashMap<&str, Option<EntityTransform>>,
        has_attached_light: impl Fn(&str) -> bool,
    ) -> Result<bool> {
        ensure!(
            self.translation.is_none(),
            "indexed translation is already active"
        );
        ensure!(
            ids.len() == scene.entities.len(),
            "indexed translation requires the original scene layout"
        );
        let picks = self
            .picks
            .iter()
            .map(|pick| (pick.entity, pick))
            .collect::<HashMap<_, _>>();
        let (order, parents) = scene.layout()?;
        let mut node_indices = vec![None; scene.entities.len()];
        let mut nodes = Vec::new();
        let mut roots = Vec::with_capacity(selected.len());
        let mut affected = vec![false; self.instances.len()];
        let mut moves_light = false;
        for index in order {
            let entity = &scene.entities[index];
            let &id = ids
                .get(entity.id.as_str())
                .context("missing indexed entity")?;
            let root = selected.get(entity.id.as_str());
            let parent_node = parents[index].and_then(|parent| node_indices[parent]);
            if root.is_none() && parent_node.is_none() {
                continue;
            }
            moves_light |= has_attached_light(&entity.id);
            let initial = root.copied().flatten().unwrap_or(entity.transform);
            ensure!(
                runtime.local_translation(id).map(|p| p.to_array()) == Some(initial.translation),
                "indexed translation requires the current authored pose"
            );
            let node = nodes.len();
            if root.is_some() {
                ensure!(
                    entity.transform.scale == initial.scale
                        && entity.transform.rotation_degrees == initial.rotation_degrees
                        && Vec3::from_array(entity.transform.translation).is_finite(),
                    "indexed translation requires finite translations on the original roots"
                );
                roots.push(Root {
                    entity: index,
                    id: entity.id.clone(),
                    runtime: id,
                    node,
                    transform: initial,
                });
            }
            let parent = match parent_node {
                Some(parent) => Parent::Moving(parent),
                None => Parent::Fixed(
                    parents[index]
                        .map_or(Some(Mat4::IDENTITY), |parent| {
                            runtime
                                .extracted_transform(*ids.get(scene.entities[parent].id.as_str())?)
                        })
                        .context("missing indexed parent pose")?,
                ),
            };
            let visual = picks.get(&id).map(|pick| {
                affected[pick.slot] = true;
                Placement {
                    slot: pick.slot,
                    visual_offset: Vec3::from_array(entity.components.visual_offset()),
                    geometry_center: pick.geometry_center,
                    sway_extent: pick.sway_extent,
                }
            });
            nodes.push(Node {
                parent,
                world: runtime
                    .extracted_transform(id)
                    .context("missing indexed world pose")?,
                translation: Vec3::from_array(initial.translation),
                visual,
            });
            node_indices[index] = Some(node);
        }
        ensure!(
            roots.len() == selected.len(),
            "unknown indexed translation root"
        );
        let moves_geometry = affected.contains(&true);
        if !moves_geometry && !moves_light {
            return Ok(false);
        }
        let static_bounds = if moves_geometry {
            let rest = &self.wind.rest;
            let mut bounds = Bounds::empty();
            for pick in self.picks.iter().filter(|pick| !affected[pick.slot]) {
                let [x, y, z, half] = rest.as_slice()[pick.slot].center_half_size;
                bounds
                    .include_instance(Vec3::new(x, y, z), Vec3::splat(half) + pick.sway_extent)?;
            }
            let partition = rest.motion_partition();
            self.wind.rest =
                rest.with_motion_partition(affected.into_iter().enumerate().filter_map(
                    |(slot, selected)| {
                        (selected || partition.is_some_and(|partition| partition.is_moving(slot)))
                            .then_some(slot)
                    },
                ))?;
            Some(bounds)
        } else {
            None
        };
        self.translation = Some(Translation {
            entity_count: scene.entities.len(),
            roots,
            nodes,
            static_bounds,
            moves_light,
        });
        Ok(true)
    }

    fn update_translation(&mut self, scene: &EntityScene, runtime: &mut Runtime) -> Result<bool> {
        let session = self
            .translation
            .as_mut()
            .context("indexed translation is inactive")?;
        ensure!(
            session.entity_count == scene.entities.len(),
            "indexed translation requires the original scene layout"
        );
        let mut changed = false;
        for root in &session.roots {
            let entity = &scene.entities[root.entity];
            let transform = entity.transform;
            ensure!(
                entity.id == root.id
                    && transform.scale == root.transform.scale
                    && transform.rotation_degrees == root.transform.rotation_degrees
                    && runtime.local_translation(root.runtime).is_some()
                    && Vec3::from_array(transform.translation).is_finite(),
                "indexed translation requires finite translations on the original roots"
            );
            changed |= transform.translation != root.transform.translation;
        }
        if !changed {
            return Ok(false);
        }

        for root in &session.roots {
            session.nodes[root.node].translation =
                Vec3::from_array(scene.entities[root.entity].transform.translation);
        }
        if let Some(bounds) = session.static_bounds {
            let (rest, bounds) = session.relocated_poses(&self.wind.rest, bounds)?;
            let relocated = session
                .nodes
                .iter()
                .filter_map(|node| node.visual.as_ref().map(|visual| visual.slot));
            self.wind.relocate(rest, &mut self.instances, relocated)?;
            self.caster_bounds = [bounds.min, bounds.max];
        }
        for root in &mut session.roots {
            let translation = session.nodes[root.node].translation;
            runtime.publish_translation(root.runtime, translation)?;
            root.transform.translation = translation.to_array();
        }
        Ok(true)
    }
}

impl Translation {
    fn relocated_poses(
        &mut self,
        rest: &ResidentVisibilityInstances,
        mut bounds: Bounds,
    ) -> Result<(ResidentVisibilityInstances, Bounds)> {
        let mut poses = rest.as_slice().to_vec();
        for index in 0..self.nodes.len() {
            let parent = match self.nodes[index].parent {
                Parent::Fixed(world) => world,
                Parent::Moving(parent) => self.nodes[parent].world,
            };
            let node = &mut self.nodes[index];
            // Translation leaves the world basis unchanged. Compose the translation column
            // in extraction order so deep or scaled branches match a full rebuild.
            node.world.w_axis = parent * node.translation.extend(1.0);
            if let Some(visual) = &node.visual {
                let center = if visual.visual_offset == Vec3::ZERO {
                    node.world.w_axis
                } else {
                    node.world * visual.visual_offset.extend(1.0)
                }
                .truncate()
                    + visual.geometry_center;
                let half = poses[visual.slot].center_half_size[3];
                bounds.include_instance(center, Vec3::splat(half) + visual.sway_extent)?;
                poses[visual.slot].center_half_size = center.extend(half).to_array();
            }
        }
        Ok((rest.with_moved_rest_instances(poses)?, bounds))
    }
}
