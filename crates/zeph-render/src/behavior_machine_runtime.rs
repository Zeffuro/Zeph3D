use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result};
use glam::{DVec3, Vec2, Vec3};
use zeph_gameplay::{GameplayValue, GameplayValueAction};
use zeph_input::PlayerActions;
use zeph_scene::{EntityId, FixedGameplayEffects, Runtime};

use crate::{
    CharacterTriggerPhase, EntityScene,
    behavior_machine::{
        BehaviorCondition, BehaviorMotion, BehaviorMotorAction, BehaviorStateMachine,
        IntegerComparison,
    },
    character::CharacterJumpSource,
};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct BehaviorMachines {
    entries: Vec<Entry>,
    motors_2d: HashMap<EntityId, usize>,
    motors_3d: HashMap<EntityId, usize>,
    triggers: Vec<(String, CharacterTriggerPhase)>,
    motor_actions: HashMap<EntityId, BehaviorMotorAction>,
    respawned_actor: Option<EntityId>,
    pointer_listeners: HashSet<EntityId>,
    pointer_target: Option<EntityId>,
    world_focused: Option<EntityId>,
    world_activated: Option<EntityId>,
}

struct Entry {
    entity: EntityId,
    name: String,
    graph: BehaviorStateMachine,
    active: usize,
    elapsed: u32,
    motion: Option<Motion>,
    motor_action_enabled: bool,
}

struct Motion {
    home: Vec3,
    position: DVec3,
    toward_far: bool,
}

impl BehaviorMachines {
    pub(crate) fn install(
        runtime: &mut Runtime,
        scene: &EntityScene,
        ids: &HashMap<EntityId, String>,
    ) -> Result<bool> {
        let mut authored = scene
            .entities
            .iter()
            .filter_map(|entity| {
                Some((
                    entity,
                    entity.components.effective_behavior_state_machine()?,
                ))
            })
            .peekable();
        if authored.peek().is_none() {
            return Ok(false);
        }
        let by_name: HashMap<_, _> = ids.iter().map(|(&id, name)| (name.as_str(), id)).collect();
        let mut machines = Self::default();
        for (entity, graph) in authored {
            let runtime_id = *by_name
                .get(entity.id.as_str())
                .context("missing behavior machine runtime entity")?;
            let active = graph
                .states
                .iter()
                .position(|state| state.name == graph.initial)
                .context("missing initial behavior state")?;
            let player_input = graph.uses_player_input();
            if graph.uses_visual_pointer() {
                machines.pointer_listeners.insert(runtime_id);
            }
            if graph.uses_motor_2d() || (player_input && entity.behavior_motor_2d_speed().is_some())
            {
                machines
                    .motors_2d
                    .insert(runtime_id, machines.entries.len());
            }
            if graph.uses_motor_3d()
                || (player_input
                    && (scene.is_character_actor(&entity.id)
                        || entity.components.character_motor_3d().is_some()))
            {
                machines
                    .motors_3d
                    .insert(runtime_id, machines.entries.len());
            }
            let motor_action_enabled = graph.uses_motor_action()
                && (scene.character.as_ref().is_some_and(|settings| {
                    settings.actor == entity.id
                        && settings.jump_source == CharacterJumpSource::StateMachine
                        && settings.motor.jump_enabled
                        && settings.motor.jump_speed > 0.0
                }) || entity
                    .components
                    .character_motor_3d()
                    .is_some_and(|settings| {
                        settings.motor.jump_enabled && settings.motor.jump_speed > 0.0
                    }));
            if motor_action_enabled && let Some(action) = graph.states[active].motor_action_on_enter
            {
                machines.motor_actions.insert(runtime_id, action);
            }
            let entry = Entry {
                entity: runtime_id,
                name: entity.id.clone(),
                graph: graph.clone(),
                active,
                elapsed: 0,
                motor_action_enabled,
                motion: graph.owns_motion().then(|| Motion {
                    home: entity.transform.local().translation,
                    position: DVec3::ZERO,
                    toward_far: true,
                }),
            };
            for (name, value) in entry.entry_values() {
                runtime.apply_gameplay_action(name, &GameplayValueAction::Set { value })?;
            }
            machines.entries.push(entry);
        }
        runtime.drive_fixed_gameplay("behavior state machines", machines, Self::step);
        Ok(true)
    }

    pub(crate) fn add_triggers<'a>(
        &mut self,
        triggers: impl Iterator<Item = (&'a str, CharacterTriggerPhase)>,
    ) {
        self.triggers
            .extend(triggers.map(|(name, phase)| (name.to_owned(), phase)));
    }

    pub(crate) fn set_pointer_target(&mut self, target: Option<EntityId>) -> bool {
        self.pointer_target = target.filter(|id| self.pointer_listeners.contains(id));
        self.pointer_target == target
    }

    pub(crate) fn pointer_target(&self) -> Option<EntityId> {
        self.pointer_target
    }

    pub(crate) fn set_world_selection(
        &mut self,
        focused: Option<EntityId>,
        activated: Option<EntityId>,
    ) {
        self.world_focused = focused;
        self.world_activated = activated;
    }

    pub(crate) fn status(&self, entity: &str) -> Option<(String, u32)> {
        let entry = self.entries.iter().find(|entry| entry.name == entity)?;
        Some((entry.graph.states[entry.active].name.clone(), entry.elapsed))
    }

    pub(crate) fn motor_intent_2d(&self, entity: EntityId) -> Option<Vec2> {
        let entry = &self.entries[*self.motors_2d.get(&entity)?];
        Some(match entry.graph.states[entry.active].motion {
            BehaviorMotion::PlayerInput => return None,
            BehaviorMotion::Motor2d { direction } => Vec2::from_array(direction),
            _ => Vec2::ZERO,
        })
    }

    pub(crate) fn motor_intent_3d(&self, entity: EntityId) -> Option<Vec2> {
        Some(match self.motor_motion_3d(entity)? {
            BehaviorMotion::PlayerInput => return None,
            BehaviorMotion::Motor3d { direction } => Vec2::from_array(direction),
            _ => Vec2::ZERO,
        })
    }

    pub(crate) fn motor_motion_3d(&self, entity: EntityId) -> Option<BehaviorMotion> {
        let entry = &self.entries[*self.motors_3d.get(&entity)?];
        Some(entry.graph.states[entry.active].motion)
    }

    pub(crate) fn take_motor_jump(runtime: &mut Runtime, entity: EntityId) -> bool {
        let mut action = None;
        runtime.update_fixed_gameplay::<Self>(|machines| {
            action = machines.motor_actions.remove(&entity);
        });
        matches!(action, Some(BehaviorMotorAction::Jump))
    }

    pub(crate) fn mark_respawn(&mut self, actor: EntityId) {
        self.respawned_actor = Some(actor);
    }

    pub(crate) fn entry_game_outputs(&self) -> BTreeSet<String> {
        self.entries
            .iter()
            .flat_map(|entry| {
                entry.graph.state_variable.as_deref().into_iter().chain(
                    entry.graph.states[entry.active]
                        .on_enter
                        .iter()
                        .map(|write| write.variable.as_str()),
                )
            })
            .filter(|name| name.starts_with(zeph_gameplay::GAME_VARIABLE_PREFIX))
            .map(str::to_owned)
            .collect()
    }

    fn step(
        &mut self,
        dt: f32,
        actions: &PlayerActions,
        values: &BTreeMap<String, GameplayValue>,
        effects: &mut FixedGameplayEffects,
    ) {
        let respawned_actor = self.respawned_actor.take();
        let world_activated = self.world_activated.take();
        for entry in &mut self.entries {
            entry.elapsed = entry.elapsed.saturating_add(1);
            let state = &entry.graph.states[entry.active];
            let transition = entry.graph.transitions.iter().find(|transition| {
                transition.from == state.name
                    && transition.conditions().all(|condition| match condition {
                        BehaviorCondition::Trigger { entity, phase } => self
                            .triggers
                            .iter()
                            .any(|(name, event)| name == entity && event == phase),
                        BehaviorCondition::AfterTicks { ticks } => entry.elapsed >= *ticks,
                        BehaviorCondition::Equals { variable, value } => {
                            values.get(variable) == Some(value)
                        }
                        BehaviorCondition::CompareInteger {
                            variable,
                            comparison,
                            value,
                        } => values
                            .get(variable)
                            .and_then(GameplayValue::integer)
                            .is_some_and(|actual| match comparison {
                                IntegerComparison::LessThan => actual < *value,
                                IntegerComparison::AtMost => actual <= *value,
                                IntegerComparison::AtLeast => actual >= *value,
                                IntegerComparison::GreaterThan => actual > *value,
                            }),
                        BehaviorCondition::Pressed { action } => actions.pressed(*action),
                        BehaviorCondition::PointerOverVisual => {
                            self.pointer_target == Some(entry.entity)
                        }
                        BehaviorCondition::PointerOutsideVisual => {
                            self.pointer_target != Some(entry.entity)
                        }
                        BehaviorCondition::WorldFocused => self.world_focused == Some(entry.entity),
                        BehaviorCondition::WorldUnfocused => {
                            self.world_focused != Some(entry.entity)
                        }
                        BehaviorCondition::WorldActivated => world_activated == Some(entry.entity),
                    })
            });
            if let Some(transition) = transition {
                entry.active = entry
                    .graph
                    .states
                    .iter()
                    .position(|state| state.name == transition.to)
                    .expect("validated behavior transition");
                entry.elapsed = 0;
                if let Some(motion) = &mut entry.motion {
                    motion.toward_far = true;
                }
                if entry.motor_action_enabled
                    && respawned_actor != Some(entry.entity)
                    && let Some(action) = entry.graph.states[entry.active].motor_action_on_enter
                {
                    self.motor_actions.insert(entry.entity, action);
                }
                for (name, value) in entry.entry_values() {
                    effects.set_value(name, value);
                }
            }
            if let Some(motion) = &mut entry.motion {
                motion.step(dt, entry.graph.states[entry.active].motion);
                effects.set_translation(entry.entity, motion.home + motion.position.as_vec3());
            }
        }
        self.triggers.clear();
    }
}

impl Entry {
    fn entry_values(&self) -> impl Iterator<Item = (&str, GameplayValue)> {
        let state = &self.graph.states[self.active];
        self.graph
            .state_variable
            .as_deref()
            .into_iter()
            .map(|name| (name, GameplayValue::Text(state.name.clone())))
            .chain(
                state
                    .on_enter
                    .iter()
                    .map(|write| (write.variable.as_str(), write.value.clone())),
            )
    }
}

impl Motion {
    fn step(&mut self, dt: f32, motion: BehaviorMotion) {
        let (offset, speed, ping_pong) = match motion {
            BehaviorMotion::Hold
            | BehaviorMotion::PlayerInput
            | BehaviorMotion::Motor2d { .. }
            | BehaviorMotion::Motor3d { .. } => {
                return;
            }
            BehaviorMotion::MoveTo { offset, speed } => (offset, speed, false),
            BehaviorMotion::PingPong { offset, speed } => (offset, speed, true),
        };
        let far = Vec3::from_array(offset).as_dvec3();
        let toward_far = !ping_pong || self.toward_far;
        let target = if toward_far { far } else { DVec3::ZERO };
        let to_target = target - self.position;
        let length = to_target.length();
        let travel = f64::from(speed) * f64::from(dt);
        if travel < length {
            self.position += to_target * (travel / length);
            return;
        }
        self.position = target;
        let span = far.length();
        if ping_pong && span > 0.0 {
            let fraction = ((travel - length) / span).rem_euclid(2.0);
            let from_target = 1.0 - (fraction - 1.0).abs();
            if toward_far {
                self.position = far * (1.0 - from_target);
            } else {
                self.position = far * from_target;
            }
            self.toward_far = if fraction < 1.0 {
                !toward_far
            } else {
                toward_far
            };
        }
    }
}
