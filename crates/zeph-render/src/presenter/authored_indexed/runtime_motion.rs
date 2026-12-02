use std::{collections::HashSet, time::Duration};

use anyhow::{Context, Result};
use glam::Vec3;
use zeph_rhi::VisibilityMesh;
use zeph_scene::{EntityId, Runtime};

use crate::{BehaviorStateMachine, Entity, EntityScene, physics_2d, picking::AuthoredGeometry};

use super::{AuthoredIndexed, Bounds, SkinInput, skin::VertexUpdates};

#[cfg(all(test, any(feature = "luau", feature = "wasm")))]
mod tests;

pub(super) struct RuntimeMotion {
    placements: Vec<Placement>,
    samples: Vec<Option<[f32; 4]>>,
    previous: Vec<Option<[f32; 4]>>,
    inactive: Vec<usize>,
    static_bounds: Bounds,
    rigid_rest: Option<VisibilityMesh>,
}

struct Placement {
    entity: EntityId,
    slot: usize,
    geometry_center: Vec3,
    sway_extent: Vec3,
    skin: Option<usize>,
    rigid_body: Option<usize>,
}

impl AuthoredIndexed {
    pub(in crate::presenter) fn prepare_runtime_motion(
        &mut self,
        scene: &EntityScene,
        geometry: &AuthoredGeometry,
    ) -> Result<()> {
        let character = scene.character.as_ref();
        let has_behavior_motion = |entity: &Entity| {
            entity
                .components
                .effective_behavior_state_machine()
                .is_some_and(BehaviorStateMachine::owns_motion)
        };
        if !self.has_deforming_geometry()
            && character.is_none()
            && !scene.has_movement_2d()
            && !scene.entities.iter().any(|entity| {
                has_behavior_motion(entity) || entity.components.character_motor_3d().is_some()
            })
            && !(scene.has_luau_scripts() && cfg!(feature = "luau")
                || scene.has_wasm_scripts() && cfg!(feature = "wasm"))
        {
            return Ok(());
        }
        let (order, parents) = scene.layout()?;
        let mut moving = HashSet::new();
        if let Some(character) = character {
            moving.insert(character.actor.as_str());
            moving.extend(
                character.colliders.iter().filter_map(|collider| {
                    collider.motion.as_ref().map(|_| collider.entity.as_str())
                }),
            );
        }
        for index in order {
            let entity = &scene.entities[index];
            if (cfg!(feature = "luau") && entity.components.active_luau().is_some())
                || (cfg!(feature = "wasm") && entity.components.active_wasm().is_some())
                || physics_2d::movement_speed(entity).is_some()
                || physics_2d::has_dynamic_body(entity)
                || entity.components.character_motor_3d().is_some()
                || has_behavior_motion(entity)
                || parents[index]
                    .is_some_and(|parent| moving.contains(scene.entities[parent].id.as_str()))
            {
                moving.insert(entity.id.as_str());
            }
        }
        let mut placements = Vec::new();
        let mut static_bounds = Bounds::empty();
        for pick in &self.picks {
            if pick.skin.is_some()
                || pick.rigid_body.is_some()
                || geometry
                    .name(pick.entity)
                    .is_some_and(|name| moving.contains(name))
            {
                placements.push(Placement {
                    entity: pick.entity,
                    slot: pick.slot,
                    geometry_center: pick.geometry_center,
                    sway_extent: pick.sway_extent,
                    skin: pick.skin,
                    rigid_body: pick.rigid_body,
                });
            } else {
                let [x, y, z, half] = self.instances.as_slice()[pick.slot].center_half_size;
                static_bounds
                    .include_instance(Vec3::new(x, y, z), Vec3::splat(half) + pick.sway_extent)?;
            }
        }
        if placements.is_empty() {
            return Ok(());
        }
        placements.sort_unstable_by_key(|placement| placement.slot);
        let rest = self
            .wind
            .with_runtime_slots(placements.iter().map(|placement| placement.slot).collect())?;
        self.instances = rest.clone();
        self.wind.rest = rest;
        let previous = placements
            .iter()
            .map(|placement| Some(self.instances.as_slice()[placement.slot].center_half_size))
            .collect();
        let count = placements.len();
        self.runtime_motion = Some(RuntimeMotion {
            previous,
            samples: Vec::with_capacity(count),
            inactive: Vec::with_capacity(count),
            placements,
            static_bounds,
            rigid_rest: (!self.rigid_bodies.is_empty()).then(|| self.mesh.clone()),
        });
        Ok(())
    }

    pub(in crate::presenter) fn sample_indexed_motion(
        &mut self,
        runtime: &Runtime,
        elapsed: Duration,
        mut input: Option<SkinInput<'_>>,
    ) -> Result<bool> {
        let Some(motion) = &mut self.runtime_motion else {
            self.sample_wind(elapsed)?;
            return Ok(false);
        };
        let rest = &self.wind.rest;
        motion.samples.clear();
        let mut updates = VertexUpdates::default();
        let mut skin_poses = Vec::new();
        let mut rigid_poses = Vec::new();
        for placement in &motion.placements {
            let transform = runtime.extracted_visual_transform(placement.entity);
            let sample = match (transform, placement.skin, placement.rigid_body) {
                (Some(model), Some(index), _) => {
                    let input = input.as_mut().context("missing indexed skin sampler")?;
                    let skin = &self.skins[index];
                    if let Some(pose) =
                        updates.stage(&self.mesh, &self.materials, skin, input, model)?
                    {
                        let bounds = pose.bounds(model);
                        skin_poses.push((index, pose));
                        Some(bounds)
                    } else {
                        Some(skin.pose.bounds(model))
                    }
                }
                (Some(model), None, Some(index)) => {
                    let rigid = &self.rigid_bodies[index];
                    let rest = motion
                        .rigid_rest
                        .as_ref()
                        .context("missing indexed rigid rest mesh")?;
                    if let Some(pose) = rigid.stage(&self.mesh, rest, &mut updates, model)? {
                        rigid_poses.push((index, pose));
                        Some(pose.bounds(model))
                    } else {
                        Some(rigid.pose.bounds(model))
                    }
                }
                (Some(model), None, None) => {
                    let half = rest.as_slice()[placement.slot].center_half_size[3];
                    Some(
                        (model.w_axis.truncate() + placement.geometry_center)
                            .extend(half)
                            .to_array(),
                    )
                }
                (None, ..) => None,
            };
            motion.samples.push(sample);
        }
        let next_mesh = updates.finish(&self.mesh)?;
        if motion.samples == motion.previous {
            self.sample_wind(elapsed)?;
            self.mesh = next_mesh;
            for (index, pose) in skin_poses {
                self.skins[index].pose = pose;
            }
            for (index, pose) in rigid_poses {
                self.rigid_bodies[index].pose = pose;
            }
            return Ok(false);
        }
        let mut bounds = motion.static_bounds;
        motion.inactive.clear();
        let mut changed_poses = None;
        for (placement, sample) in motion.placements.iter().zip(&motion.samples) {
            let Some(next) = *sample else {
                motion.inactive.push(placement.slot);
                continue;
            };
            let previous = rest.as_slice()[placement.slot].center_half_size;
            let [x, y, z, half] = next;
            let center = Vec3::new(x, y, z);
            bounds.include_instance(center, Vec3::splat(half) + placement.sway_extent)?;
            if next != previous {
                changed_poses.get_or_insert_with(|| rest.as_slice().to_vec())[placement.slot]
                    .center_half_size = next;
            }
        }
        let rest = match changed_poses {
            Some(poses) => rest.with_moved_rest_instances(poses)?,
            None => rest.clone(),
        };
        let rest = rest.with_inactive_slots(&motion.inactive)?;
        self.wind.replace_rest(rest, &mut self.instances, elapsed)?;
        self.mesh = next_mesh;
        for (index, pose) in skin_poses {
            self.skins[index].pose = pose;
        }
        for (index, pose) in rigid_poses {
            self.rigid_bodies[index].pose = pose;
        }
        std::mem::swap(&mut motion.samples, &mut motion.previous);
        if !bounds.min.is_finite() {
            return Ok(false);
        }
        let previous = std::mem::replace(&mut self.caster_bounds, [bounds.min, bounds.max]);
        Ok(self.caster_bounds != previous)
    }
}
