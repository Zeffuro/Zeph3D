use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use glam::Mat4;

use crate::{
    BehaviorStateMachine, CharacterTriggerPhase, Entity, EntityScene,
    components::rigid_body_parent_basis, entity_scene::world_matrix, physics_2d,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum LegacyRigidBodyRole {
    CheckpointTarget,
    CheckpointSpawn,
    TrialTarget,
}

impl LegacyRigidBodyRole {
    fn conflict(self) -> &'static str {
        match self {
            Self::CheckpointTarget => "Rigid Body 3D cannot move a checkpoint target.",
            Self::CheckpointSpawn => "Rigid Body 3D cannot move a checkpoint spawn.",
            Self::TrialTarget => "Rigid Body 3D cannot move a Trial target.",
        }
    }
}

const HIDDEN_TRIAL_CONFLICT: &str =
    "Rigid Body 3D cannot be inside a Trial target branch because it can be hidden.";
const MOVING_ANCESTOR_CONFLICT: &str =
    "3D physics needs fixed ancestors. Move this prop to a separate root.";

impl Entity {
    pub fn behavior_motor_2d_speed(&self) -> Option<f32> {
        physics_2d::movement_speed(self)
    }

    fn component_movement_conflict(&self) -> Option<&'static str> {
        let components = &self.components;
        if components.active_luau().is_some() || components.active_wasm().is_some() {
            Some("Use a separate entity from the enabled script for 3D physics.")
        } else if components.game_components().next().is_some() {
            Some("Use a separate entity from the gameplay plugin for 3D physics.")
        } else if components
            .effective_behavior_state_machine()
            .is_some_and(BehaviorStateMachine::owns_motion)
        {
            Some("Use a separate entity from the Gameplay State Machine that moves this entity.")
        } else {
            None
        }
    }

    fn moves_in_spatial_physics(&self, other_driver: bool) -> bool {
        let components = &self.components;
        other_driver
            || components.character_motor_3d().is_some()
            || components.has_box_collider_3d() && components.rigid_body_3d().is_some()
            || components.rigid_body_2d().is_some()
            || components
                .character_body_2d()
                .is_some_and(|body| body.enabled)
    }
}

impl EntityScene {
    pub(crate) fn is_character_actor(&self, id: &str) -> bool {
        self.character
            .as_ref()
            .is_some_and(|settings| settings.actor == id)
    }

    pub(crate) fn behavior_machines(&self) -> impl Iterator<Item = (&str, &BehaviorStateMachine)> {
        self.entities.iter().filter_map(|entity| {
            Some((
                entity.id.as_str(),
                entity.components.effective_behavior_state_machine()?,
            ))
        })
    }

    pub(crate) fn behavior_uses_visual_pointer(&self) -> bool {
        self.behavior_machines()
            .any(|(_, machine)| machine.uses_visual_pointer())
    }

    pub fn behavior_trigger_available(&self, id: &str, phase: CharacterTriggerPhase) -> bool {
        if self.character.as_ref().is_some_and(|settings| {
            settings
                .colliders
                .iter()
                .any(|collider| collider.entity == id && collider.trigger)
        }) {
            return true;
        }
        self.entities.iter().any(|entity| {
            entity.id == id
                && (((entity.components.box_trigger_3d().is_some()
                    || entity.components.bone_trigger_3d().is_some())
                    && (phase != CharacterTriggerPhase::Interacted || self.character.is_some()))
                    || (phase != CharacterTriggerPhase::Interacted
                        && entity
                            .components
                            .collider_2d()
                            .is_some_and(|collider| collider.sensor)))
        })
    }

    pub(super) fn validate_behavior_triggers(&self) -> Result<()> {
        for (id, machine) in self.behavior_machines() {
            self.validate_behavior_machine_triggers(id, machine)?;
        }
        Ok(())
    }

    pub(crate) fn validate_behavior_machine_triggers(
        &self,
        id: &str,
        machine: &BehaviorStateMachine,
    ) -> Result<()> {
        for (target, phase) in machine.trigger_references() {
            ensure!(
                self.behavior_trigger_available(target, phase),
                "gameplay state machine on {id:?} requires a trigger supporting {phase:?} at {target:?}"
            );
        }
        Ok(())
    }

    pub(super) fn validate_behavior_motion(
        &self,
        order: &[usize],
        parents: &[Option<usize>],
    ) -> Result<()> {
        let mut has_visual_motion = false;
        let mut visual_for = self.visual_resolver();
        for entity in &self.entities {
            if let Some(machine) = entity.components.effective_behavior_state_machine() {
                ensure!(
                    !machine.uses_visual_pointer()
                        || visual_for(entity).is_some()
                        || entity.components.pointer_area().is_some(),
                    "gameplay state machine on {:?} needs a Visual or Pointer Area for its pointer conditions",
                    entity.id
                );
                ensure!(
                    !machine.uses_world_selection()
                        || entity.components.world_selection_order().is_some(),
                    "gameplay state machine on {:?} needs World Selectable for its world focus conditions",
                    entity.id
                );
                let player_3d = self.is_character_actor(&entity.id);
                let movement_2d = entity.behavior_motor_2d_speed().is_some();
                ensure!(
                    !machine.uses_motor_2d() || movement_2d,
                    "gameplay state 2D motor motion on {:?} requires an enabled Character Body 2D, a solid 2D collider and Top-Down Movement on the same entity",
                    entity.id
                );
                ensure!(
                    !machine.uses_motor_3d()
                        || player_3d
                        || entity.components.character_motor_3d().is_some(),
                    "gameplay state 3D motor motion on {:?} requires Character Motor 3D on the same entity or a Character Controller bound to it",
                    entity.id
                );
                ensure!(
                    !machine.uses_player_input()
                        || player_3d
                        || movement_2d
                        || entity.components.character_motor_3d().is_some(),
                    "gameplay state player input on {:?} requires Character Motor 3D, the Character Controller actor, or an enabled Character Body 2D with a solid 2D collider and Top-Down Movement",
                    entity.id
                );
                ensure!(
                    !machine.uses_motor_action()
                        || player_3d
                        || entity.components.character_motor_3d().is_some(),
                    "gameplay state motor action on {:?} requires Character Motor 3D on the same entity or a Character Controller bound to it",
                    entity.id
                );
                has_visual_motion |= machine.owns_motion();
            }
        }
        if !has_visual_motion {
            return Ok(());
        }

        let mut controlled = HashSet::new();
        if let Some(character) = &self.character {
            controlled.insert(character.actor.as_str());
            controlled.extend(
                character
                    .colliders
                    .iter()
                    .map(|collider| collider.entity.as_str()),
            );
        }
        if let Some(navigation) = &self.navigation {
            controlled.extend(navigation.units.iter().map(String::as_str));
        }
        if let Some(duel) = &self.duel {
            controlled.extend(duel.fighters.iter().map(String::as_str));
        }

        let mut contains_body = vec![false; self.entities.len()];
        for &index in order.iter().rev() {
            let entity = &self.entities[index];
            let components = &entity.components;
            let blocked = contains_body[index]
                || controlled.contains(entity.id.as_str())
                || components.box_trigger_3d().is_some()
                || components.character_body_2d().is_some()
                || components.collider_2d().is_some();
            if components
                .effective_behavior_state_machine()
                .is_some_and(BehaviorStateMachine::owns_motion)
            {
                ensure!(
                    !blocked
                        && components.active_luau().is_none()
                        && components.active_wasm().is_none()
                        && components.game_components().next().is_none(),
                    "gameplay state motion on {:?} needs a visual branch without another movement driver or physics body",
                    entity.id
                );
            }
            if let Some(parent) = parents[index] {
                contains_body[parent] |= blocked;
            }
        }
        Ok(())
    }

    pub(super) fn validate_spatial_motors(
        &self,
        order: &[usize],
        parents: &[Option<usize>],
        world: &[Mat4],
    ) -> Result<()> {
        if !self.entities.iter().any(|entity| {
            entity.components.character_motor_3d().is_some()
                || entity.components.has_box_collider_3d()
                || entity.components.box_trigger_3d().is_some()
                || entity.components.rigid_body_3d().is_some()
        }) {
            return Ok(());
        }

        let controlled = self.scene_movement_drivers().collect::<HashSet<_>>();
        let legacy_colliders = self.scene_legacy_colliders().collect::<HashSet<_>>();

        let legacy_roles = self.legacy_rigid_body_roles();
        let mut motion = vec![(false, false, false); self.entities.len()];
        for &index in order {
            let entity = &self.entities[index];
            let id = entity.id.as_str();
            let components = &entity.components;
            let motor = components.character_motor_3d();
            let collider = components.has_box_collider_3d();
            let trigger = components.box_trigger_3d().is_some();
            let rigid = components.rigid_body_3d().is_some();
            let dynamic = rigid && collider;
            let body_2d = components.character_body_2d();
            let parent = parents[index];
            let (moving_parent, under_rigid_body, under_trial_target) =
                parent.map_or((false, false, false), |i| motion[i]);
            let legacy_role = legacy_roles.get(id).copied();
            let other_driver =
                controlled.contains(id) || entity.component_movement_conflict().is_some();

            if motor.is_some() || collider || rigid || trigger {
                ensure!(
                    !(motor.is_some() && collider),
                    "{id:?} cannot combine Character Motor 3D and Box Collider 3D"
                );
                ensure!(
                    !legacy_colliders.contains(id),
                    "{id:?} already has a collider assigned by the scene Character Controller"
                );
                ensure!(
                    body_2d.is_none()
                        && components.rigid_body_2d().is_none()
                        && components.collider_2d().is_none()
                        && components.top_down_movement().is_none(),
                    "{id:?} cannot combine 2D and 3D physics components"
                );
                ensure!(
                    !other_driver,
                    "3D physics on {id:?} requires an entity without another movement driver"
                );
            }
            if motor.is_some() || collider || trigger {
                ensure!(
                    !moving_parent,
                    "3D physics on {id:?} requires fixed ancestors"
                );
            }
            if under_rigid_body {
                ensure!(
                    !controlled.contains(id) && !legacy_colliders.contains(id),
                    "{id:?} cannot have another movement driver or collider under a Rigid Body 3D"
                );
            }
            if (dynamic || under_rigid_body)
                && let Some(role) = legacy_role
            {
                anyhow::bail!("{id:?}: {}", role.conflict());
            }
            if dynamic {
                ensure!(!under_trial_target, "{id:?}: {HIDDEN_TRIAL_CONFLICT}");
                rigid_body_parent_basis(parent.map_or(Mat4::IDENTITY, |parent| world[parent]))
                    .with_context(|| format!("3D physics on {id:?}"))?;
            }
            if motor.is_some_and(|settings| settings.face_movement) {
                crate::spatial_motors::facing_parent_rotation(
                    parent.map_or(Mat4::IDENTITY, |parent| world[parent]),
                )
                .with_context(|| format!("Character Motor 3D on {id:?}"))?;
            }
            motion[index] = (
                moving_parent || entity.moves_in_spatial_physics(other_driver),
                under_rigid_body || dynamic,
                under_trial_target || legacy_role == Some(LegacyRigidBodyRole::TrialTarget),
            );
        }
        Ok(())
    }

    pub(super) fn scene_movement_drivers(&self) -> impl Iterator<Item = &str> {
        self.character
            .iter()
            .flat_map(|character| {
                std::iter::once(character.actor.as_str()).chain(
                    character
                        .colliders
                        .iter()
                        .filter(|collider| collider.motion.is_some())
                        .map(|collider| collider.entity.as_str()),
                )
            })
            .chain(
                self.navigation
                    .iter()
                    .flat_map(|navigation| navigation.units.iter().map(String::as_str)),
            )
            .chain(
                self.duel
                    .iter()
                    .flat_map(|duel| duel.fighters.iter().map(String::as_str)),
            )
    }

    pub(super) fn scene_legacy_colliders(&self) -> impl Iterator<Item = &str> {
        self.character
            .iter()
            .flat_map(|character| character.colliders.iter())
            .map(|collider| collider.entity.as_str())
    }

    pub fn spatial_physics_movement_conflict(&self, entity: &Entity) -> Option<&'static str> {
        entity.component_movement_conflict().or_else(|| {
            self.scene_movement_drivers()
                .any(|id| id == entity.id)
                .then_some("Use a separate entity from the scene's character or gameplay actor for 3D physics.")
        })
    }

    pub fn spatial_physics_ancestor_conflict<'a>(
        &'a self,
        entity: &'a Entity,
        lookup: impl FnMut(&str) -> Option<&'a Entity>,
    ) -> Option<&'static str> {
        entity.parent.as_ref()?;
        let path = self.path_to_root(entity, lookup).ok()?;
        self.moving_ancestor_conflict(&path[1..])
    }

    fn moving_ancestor_conflict(&self, ancestors: &[&Entity]) -> Option<&'static str> {
        ancestors
            .iter()
            .any(|entity| {
                entity.moves_in_spatial_physics(
                    self.spatial_physics_movement_conflict(entity).is_some(),
                )
            })
            .then_some(MOVING_ANCESTOR_CONFLICT)
    }

    pub fn rigid_body_3d_activation_conflict<'a>(
        &'a self,
        entity: &'a Entity,
        lookup: impl FnMut(&str) -> Option<&'a Entity>,
        descendants: impl Iterator<Item = &'a Entity>,
    ) -> Option<&'static str> {
        const PARENT_CONFLICT: &str =
            "Rigid Body 3D needs uniform parent world scale and no shear.";
        let roles = self.legacy_rigid_body_roles();
        if let Some(role) = roles.get(entity.id.as_str()) {
            return Some(role.conflict());
        }
        let mut descendants = descendants.peekable();
        if descendants.peek().is_some() {
            let controlled = self
                .scene_movement_drivers()
                .chain(self.scene_legacy_colliders())
                .collect::<HashSet<_>>();
            for descendant in descendants {
                let id = descendant.id.as_str();
                if roles.contains_key(id) {
                    return Some("Move the checkpoint or Trial entity outside this prop's branch.");
                }
                let components = &descendant.components;
                if controlled.contains(id)
                    || components.has_box_collider_3d()
                    || components.box_trigger_3d().is_some()
                    || components.character_motor_3d().is_some()
                    || components.collider_2d().is_some()
                {
                    return Some(
                        "Move the child collider or controller outside this prop's branch.",
                    );
                }
            }
        }
        entity.parent.as_ref()?;
        let Ok(path) = self.path_to_root(entity, lookup) else {
            return Some(PARENT_CONFLICT);
        };
        if path[1..]
            .iter()
            .any(|parent| roles.get(parent.id.as_str()) == Some(&LegacyRigidBodyRole::TrialTarget))
        {
            return Some(HIDDEN_TRIAL_CONFLICT);
        }
        if let Some(reason) = self.moving_ancestor_conflict(&path[1..]) {
            return Some(reason);
        }
        let parent_world = path[1..].iter().rev().try_fold(None, |parent, current| {
            world_matrix(current, parent).map(Some)
        });
        parent_world
            .and_then(|world| rigid_body_parent_basis(world.unwrap_or(Mat4::IDENTITY)))
            .is_err()
            .then_some(PARENT_CONFLICT)
    }

    fn legacy_rigid_body_roles(&self) -> HashMap<&str, LegacyRigidBodyRole> {
        let mut roles = HashMap::new();
        if let Some(character) = &self.character {
            for checkpoint in &character.checkpoints {
                roles.insert(
                    checkpoint.entity.as_str(),
                    LegacyRigidBodyRole::CheckpointTarget,
                );
            }
            for checkpoint in &character.checkpoints {
                roles
                    .entry(checkpoint.spawn.as_str())
                    .or_insert(LegacyRigidBodyRole::CheckpointSpawn);
            }
            if let Some(trial) = &character.trial {
                roles.extend(
                    trial
                        .targets
                        .iter()
                        .map(|target| (target.entity.as_str(), LegacyRigidBodyRole::TrialTarget)),
                );
            }
        }
        roles
    }
}
