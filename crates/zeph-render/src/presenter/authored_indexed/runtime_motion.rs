use std::{collections::HashSet, time::Duration};

use anyhow::{Context, Result};
use glam::Vec3;
use zeph_rhi::VisibilityMesh;
use zeph_scene::{DrawInstance, EntityId, Runtime, VisualSlot};

use crate::{BehaviorStateMachine, Entity, EntityScene, physics_2d, picking::AuthoredGeometry};

use super::{AuthoredIndexed, Bounds, SkinInput, shared::SharedMotion, skin::VertexUpdates};

#[cfg(all(test, any(feature = "luau", feature = "wasm")))]
mod tests;

pub(super) struct RuntimeMotion {
    placements: Vec<Placement>,
    samples: Vec<Option<[f32; 4]>>,
    previous: Vec<Option<[f32; 4]>>,
    inactive: Vec<usize>,
    changed_poses: Vec<(usize, [f32; 4])>,
    static_bounds: Bounds,
    rigid_rest: Option<VisibilityMesh>,
    sampled_visuals: HashSet<EntityId>,
    changed_visuals: HashSet<EntityId>,
    body_hidden: bool,
    shared: SharedMotion,
    runtime_slots: Vec<(usize, Vec3)>,
}

struct Placement {
    entity: EntityId,
    visual_slot: VisualSlot,
    slot: usize,
    geometry_center: Vec3,
    skin: Option<usize>,
    rigid_body: Option<usize>,
}

impl AuthoredIndexed {
    pub(in crate::presenter) fn may_use_script_bases(&self) -> bool {
        self.prefabs.is_some()
            || self
                .runtime_motion
                .as_ref()
                .is_some_and(|motion| !motion.shared.is_empty())
    }

    pub(in crate::presenter) fn track_indexed_visual_changes(
        &self,
        runtime: &mut Runtime,
    ) -> Result<()> {
        if let Some(motion) = &self.runtime_motion {
            runtime.track_extracted_visual_changes(
                motion
                    .placements
                    .iter()
                    .filter(|placement| placement.rigid_body.is_some())
                    .map(|placement| placement.entity)
                    .chain(motion.shared.entities()),
            )?;
        }
        #[cfg(any(feature = "luau", feature = "wasm"))]
        SharedMotion::constrain_script_edits(
            runtime,
            self.runtime_motion.as_ref().map(|motion| &motion.shared),
            self.prefabs.as_deref(),
        );
        Ok(())
    }

    pub(in crate::presenter) fn prepare_runtime_motion(
        &mut self,
        scene: &EntityScene,
        geometry: &AuthoredGeometry,
        initial: &[DrawInstance],
        enable_shared: bool,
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
        let mut shared = SharedMotion::default();
        let mut runtime_slots = Vec::new();
        debug_assert_eq!(self.picks.len(), initial.len());
        for (pick, model) in self.picks.iter().zip(initial) {
            debug_assert_eq!(pick.entity, model.entity);
            let moves = pick.skin.is_some()
                || pick.rigid_body.is_some()
                || geometry
                    .name(pick.entity)
                    .is_some_and(|name| moving.contains(name));
            if moves {
                runtime_slots.push((pick.slot, pick.sway_extent));
            }
            if enable_shared && pick.skin.is_none() && pick.rigid_body.is_none() {
                let half = self.instances.instance(pick.slot).center_half_size[3];
                shared.insert(pick, model.transform, half);
            } else if moves {
                placements.push(Placement {
                    entity: pick.entity,
                    visual_slot: VisualSlot::default(),
                    slot: pick.slot,
                    geometry_center: pick.geometry_center,
                    skin: pick.skin,
                    rigid_body: pick.rigid_body,
                });
            }
        }
        if runtime_slots.is_empty() && shared.is_empty() {
            return Ok(());
        }
        placements.sort_unstable_by_key(|placement| placement.slot);
        runtime_slots.sort_unstable_by_key(|&(slot, _)| slot);
        if !runtime_slots.is_empty() {
            let rest = self
                .wind
                .with_runtime_slots(runtime_slots.iter().map(|&(slot, _)| slot).collect())?;
            self.instances = rest.clone();
            self.wind.rest = rest;
        }
        let static_bounds = self.static_caster_bounds(&runtime_slots)?;
        let previous = placements
            .iter()
            .map(|placement| Some(self.instances.instance(placement.slot).center_half_size))
            .collect();
        let count = placements.len();
        self.runtime_motion = Some(RuntimeMotion {
            previous,
            samples: Vec::with_capacity(count),
            inactive: Vec::with_capacity(count),
            changed_poses: Vec::new(),
            placements,
            static_bounds,
            rigid_rest: (!self.rigid_bodies.is_empty()).then(|| self.mesh.clone()),
            sampled_visuals: HashSet::new(),
            changed_visuals: HashSet::new(),
            body_hidden: false,
            shared,
            runtime_slots,
        });
        Ok(())
    }

    pub(in crate::presenter) fn sample_indexed_motion(
        &mut self,
        runtime: &mut Runtime,
        elapsed: Duration,
        mut input: Option<SkinInput<'_>>,
        body: Option<&HashSet<EntityId>>,
        hidden: Option<&HashSet<EntityId>>,
    ) -> Result<bool> {
        let Some(motion) = &mut self.runtime_motion else {
            self.sample_wind(elapsed)?;
            return Ok(false);
        };
        let rest = &self.wind.rest;
        if motion.body_hidden != hidden.is_some()
            && let Some(body) = body
        {
            motion.changed_visuals.extend(body.iter().copied());
        }
        if motion.rigid_rest.is_some() || !motion.shared.is_empty() {
            runtime.take_extracted_visual_changes(&mut motion.sampled_visuals);
            motion
                .changed_visuals
                .extend(motion.sampled_visuals.drain());
            motion.shared.prepare(
                runtime,
                &motion.changed_visuals,
                rest,
                &motion.runtime_slots,
                hidden,
            )?;
        }
        motion.samples.clear();
        let mut updates = VertexUpdates::default();
        let mut skin_poses = Vec::new();
        let mut rigid_poses = Vec::new();
        let read_transform = runtime.visual_transform_reader();
        for (placement, &previous) in motion.placements.iter_mut().zip(&motion.previous) {
            if placement.rigid_body.is_some() && !motion.changed_visuals.contains(&placement.entity)
            {
                motion.samples.push(previous);
                continue;
            }
            let transform = read_transform(placement.entity, &mut placement.visual_slot);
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
                    let half = rest.instance(placement.slot).center_half_size[3];
                    Some(
                        (model.w_axis.truncate() + placement.geometry_center)
                            .extend(half)
                            .to_array(),
                    )
                }
                (None, ..) => None,
            };
            motion.samples.push(
                sample.filter(|_| hidden.is_none_or(|hidden| !hidden.contains(&placement.entity))),
            );
        }
        let next_mesh = updates.finish(&self.mesh)?;
        if motion.samples == motion.previous && !motion.shared.changed() {
            self.wind.sample(elapsed, &mut self.instances)?;
            self.mesh = next_mesh;
            for (index, pose) in skin_poses {
                self.skins[index].pose = pose;
            }
            self.decal_rigid_revision += u64::from(!rigid_poses.is_empty());
            for (index, pose) in rigid_poses {
                self.rigid_bodies[index].pose = pose;
            }
            motion.changed_visuals.clear();
            motion.body_hidden = hidden.is_some();
            return Ok(false);
        }
        let mut added_slots = Vec::new();
        let (rest, dynamic, static_bounds) = if motion.shared.added.is_empty() {
            (
                rest.clone(),
                motion.runtime_slots.as_slice(),
                motion.static_bounds,
            )
        } else {
            added_slots.extend_from_slice(&motion.runtime_slots);
            added_slots.extend_from_slice(&motion.shared.added);
            added_slots.sort_unstable_by_key(|&(slot, _)| slot);
            let expanded = self
                .wind
                .with_runtime_slots(added_slots.iter().map(|&(slot, _)| slot).collect())?;
            let bounds = static_caster_bounds(&self.picks, rest, &added_slots)?;
            (expanded, added_slots.as_slice(), bounds)
        };
        motion.inactive.clear();
        motion.changed_poses.clear();
        let mut legacy = motion
            .placements
            .iter()
            .zip(motion.samples.iter().copied())
            .peekable();
        for &(slot, _) in dynamic {
            if legacy
                .peek()
                .is_some_and(|(placement, _)| placement.slot == slot)
            {
                match legacy.next().unwrap().1 {
                    Some(next) if next != rest.instance(slot).center_half_size => {
                        motion.changed_poses.push((slot, next));
                    }
                    None => motion.inactive.push(slot),
                    _ => {}
                }
            } else if !motion.shared.active(slot, &rest) {
                motion.inactive.push(slot);
            }
        }
        let rest = rest
            .with_rest_pose_updates(&motion.changed_poses)?
            .with_rest_basis_updates(&motion.shared.poses)?
            .with_inactive_slots(&motion.inactive)?;
        let mut bounds = static_bounds;
        for &(slot, sway) in dynamic {
            if rest.slot_active(slot) {
                let [x, y, z, half] = rest.instance(slot).center_half_size;
                bounds.include_instance(Vec3::new(x, y, z), Vec3::splat(half) + sway)?;
            }
        }
        let relocated = motion
            .changed_poses
            .iter()
            .map(|&(slot, _)| slot)
            .chain(motion.shared.poses.iter().map(|pose| pose.slot));
        self.wind
            .replace_rest(rest, &mut self.instances, elapsed, relocated)?;
        if !added_slots.is_empty() {
            motion.static_bounds = static_bounds;
            motion.runtime_slots = added_slots;
        }
        self.mesh = next_mesh;
        for (index, pose) in skin_poses {
            self.skins[index].pose = pose;
        }
        self.decal_rigid_revision += u64::from(!rigid_poses.is_empty());
        for (index, pose) in rigid_poses {
            self.rigid_bodies[index].pose = pose;
        }
        motion.changed_visuals.clear();
        motion.body_hidden = hidden.is_some();
        std::mem::swap(&mut motion.samples, &mut motion.previous);
        let previous = std::mem::replace(&mut self.caster_bounds, [bounds.min, bounds.max]);
        Ok(self.caster_bounds != previous)
    }

    fn static_caster_bounds(&self, moving: &[(usize, Vec3)]) -> Result<Bounds> {
        static_caster_bounds(&self.picks, &self.wind.rest, moving)
    }
}

fn static_caster_bounds(
    picks: &[super::IndexedPick],
    rest: &zeph_rhi::ResidentVisibilityInstances,
    moving: &[(usize, Vec3)],
) -> Result<Bounds> {
    let mut bounds = Bounds::empty();
    for pick in picks {
        if moving
            .binary_search_by_key(&pick.slot, |&(slot, _)| slot)
            .is_err()
        {
            let [x, y, z, half] = rest.instance(pick.slot).center_half_size;
            bounds.include_instance(Vec3::new(x, y, z), Vec3::splat(half) + pick.sway_extent)?;
        }
    }
    Ok(bounds)
}
