use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use serde::Serialize;
use zeph_asset::SkinAsset;
use zeph_gameplay::{
    GameplayValue,
    properties::{AnimationInputWatch, EntityAnimationProperties},
};
use zeph_input::PlayerActions;
#[cfg(any(feature = "luau", feature = "wasm"))]
use zeph_scene::prefab_spawn::PrefabSpawnEvent;
use zeph_scene::{AnimationProperties, EntityId, Runtime};

#[cfg(any(feature = "luau", feature = "wasm"))]
use crate::SpawnedClipSnapshot;
use crate::animation_machine::{
    AnimationControllerSample, AnimationMachinePose, AnimationMachineSnapshot, AnimationState,
    AnimationStateMachine, Animator,
};
use crate::{EntityScene, SpriteAnimation};

#[cfg(test)]
mod tests;

pub(crate) fn resolve(skin: &SkinAsset, machine: &AnimationStateMachine) -> Result<Animator> {
    Animator::new(machine, |name| {
        let mut matches = skin
            .clips()
            .iter()
            .enumerate()
            .filter(|(index, _)| skin.clip_name(*index) == Some(name));
        let (index, clip) = matches.next()?;
        matches.next().is_none().then_some((index, clip.duration))
    })
}

pub(crate) fn resolve_sprite(
    animation: &SpriteAnimation,
    machine: Option<&AnimationStateMachine>,
) -> Result<Animator> {
    let expose_properties = machine.is_some();
    let default;
    let machine = if let Some(machine) = machine {
        machine
    } else {
        default = AnimationStateMachine {
            initial: animation.initial.clone(),
            states: vec![AnimationState {
                name: animation.initial.clone(),
                clip: animation.initial.clone(),
                looping: true,
                playback_speed: 1.0,
            }],
            inputs: BTreeMap::new(),
            transitions: Vec::new(),
        };
        &default
    };
    let animator = Animator::new(machine, |name| {
        let (index, clip) = animation
            .clips
            .iter()
            .enumerate()
            .find(|(_, clip)| clip.name == name)?;
        Some((index, clip.duration()))
    })?;
    Ok(if expose_properties {
        animator
    } else {
        animator.without_script_properties()
    })
}

#[derive(Clone, Copy)]
pub(crate) enum AnimationTarget {
    Skin(u32),
    Sprite(u32),
    #[cfg(any(feature = "luau", feature = "wasm"))]
    SpawnedSkin(EntityId),
    #[cfg(any(feature = "luau", feature = "wasm"))]
    SpawnedSprite(EntityId),
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) struct PrefabAnimator {
    pub(crate) member: usize,
    pub(crate) sprite: bool,
    pub(crate) property_target: bool,
    pub(crate) animator: Animator,
}

#[derive(Default)]
pub(crate) struct AnimationMachines {
    entries: Vec<Entry>,
    spawned: Vec<Entry>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    spawned_indices: HashMap<EntityId, usize>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    spawn_recipes: BTreeMap<usize, Vec<PrefabAnimator>>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    next_instance: u64,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    dynamic_properties: bool,
}

struct Entry {
    target: AnimationTarget,
    entity: String,
    property_owner: Option<PropertyOwner>,
    animator: Animator,
    controller: Controller,
    motion: Option<AnimationControllerSample>,
}

impl Entry {
    fn inspect_with_inputs<'a, R>(
        &'a self,
        properties: &'a AnimationProperties,
        inspect: impl FnOnce(AnimationMachineSnapshot<'a>, Option<&'a EntityAnimationProperties>) -> R,
    ) -> R {
        let inputs = self
            .property_owner
            .as_ref()
            .filter(|owner| owner.inputs.has_overrides())
            .and_then(|owner| properties.get(&owner.entity))
            .or_else(|| self.animator.initial_properties());
        inspect(self.animator.snapshot(), inputs)
    }
}

struct PropertyOwner {
    entity: EntityId,
    inputs: AnimationInputWatch,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl PropertyOwner {
    fn new(
        entity: EntityId,
        animator: &Animator,
        properties: &mut AnimationProperties,
    ) -> Option<Self> {
        let mut initial = animator.initial_properties()?.clone();
        let inputs = initial.watch_inputs();
        properties.insert(entity, initial);
        Some(Self { entity, inputs })
    }
}

#[derive(Default)]
enum Controller {
    #[default]
    None,
    Player,
    Spatial(String),
    Planar(String),
}

impl AnimationMachines {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn set_spawn_recipes(&mut self, recipes: BTreeMap<usize, Vec<PrefabAnimator>>) {
        self.spawn_recipes = recipes;
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    fn apply_prefab_commits(
        &mut self,
        events: &[PrefabSpawnEvent],
        properties: &mut AnimationProperties,
    ) {
        for event in events {
            match event {
                PrefabSpawnEvent::Spawned {
                    recipe, entities, ..
                } => {
                    let Some(recipe) = self.spawn_recipes.get(recipe) else {
                        continue;
                    };
                    let instance = self.next_instance;
                    self.next_instance += 1;
                    for member in recipe {
                        let entity = entities[member.member];
                        let target = if member.sprite {
                            AnimationTarget::SpawnedSprite(entity)
                        } else {
                            AnimationTarget::SpawnedSkin(entity)
                        };
                        let property_owner = (member.property_target || self.dynamic_properties)
                            .then(|| PropertyOwner::new(entity, &member.animator, properties))
                            .flatten();
                        self.spawned_indices.insert(entity, self.spawned.len());
                        self.spawned.push(Entry {
                            target,
                            entity: format!("runtime/animation/{instance}/{}", member.member),
                            property_owner,
                            animator: member.animator.fresh(),
                            controller: Controller::None,
                            motion: None,
                        });
                    }
                }
                PrefabSpawnEvent::Retired { entities } => {
                    for entity in entities {
                        properties.remove(entity);
                    }
                    self.retire_spawned(entities);
                }
            }
        }
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn retire_spawned(&mut self, entities: &[EntityId]) {
        let mut next = 0;
        let indices = &mut self.spawned_indices;
        self.spawned.retain(|entry| match entry.target {
            AnimationTarget::SpawnedSkin(entity) | AnimationTarget::SpawnedSprite(entity) => {
                if entities.contains(&entity) {
                    indices.remove(&entity);
                    return false;
                }
                *indices.get_mut(&entity).expect("spawned animator index") = next;
                next += 1;
                true
            }
            _ => unreachable!("spawned animator must target a spawned visual"),
        });
    }

    pub(crate) fn add(&mut self, target: AnimationTarget, entity: &str, animator: Animator) {
        self.entries.push(Entry {
            target,
            entity: entity.to_owned(),
            property_owner: None,
            animator,
            controller: Controller::None,
            motion: None,
        });
    }

    pub(crate) fn append(&mut self, mut other: Self) {
        self.entries.append(&mut other.entries);
    }

    pub(crate) fn install(
        mut self,
        runtime: &mut Runtime,
        scene: &EntityScene,
        ids: &HashMap<EntityId, String>,
        _has_rays: bool,
    ) -> bool {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        let observe = !self.spawn_recipes.is_empty();
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        let observe = false;
        if self.entries.is_empty() && !observe {
            return false;
        }
        let mut controlled = scene.animation_controller_resolver();
        let mut planar_controller = scene.animation_2d_controller_resolver();
        #[cfg(any(feature = "luau", feature = "wasm"))]
        let property_targets: HashMap<_, _> = {
            self.dynamic_properties = runtime.uses_runtime_animation_properties(_has_rays);
            if self.dynamic_properties && (_has_rays || runtime.script_trigger_events_enabled()) {
                ids.iter().map(|(&id, name)| (name.as_str(), id)).collect()
            } else {
                runtime
                    .native_script_reference_targets()
                    .into_iter()
                    .filter_map(|id| Some((ids.get(&id)?.as_str(), id)))
                    .collect()
            }
        };
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        let _ = ids;
        #[allow(unused_mut)]
        let mut properties = AnimationProperties::default();
        for entry in &mut self.entries {
            #[cfg(any(feature = "luau", feature = "wasm"))]
            if let Some(&id) = property_targets.get(entry.entity.as_str()) {
                entry.property_owner = PropertyOwner::new(id, &entry.animator, &mut properties);
            }
            let planar = match entry.target {
                AnimationTarget::Sprite(_) => planar_controller(&entry.entity),
                _ => None,
            };
            entry.controller = match (planar, controlled(&entry.entity)) {
                (Some(body), _) => Controller::Planar(body.to_owned()),
                (_, Some(body))
                    if scene
                        .character
                        .as_ref()
                        .is_some_and(|settings| settings.actor == body) =>
                {
                    Controller::Player
                }
                (_, Some(body)) => Controller::Spatial(body.to_owned()),
                _ => Controller::None,
            };
        }
        runtime.track_fixed_animation("animation state machines", self, properties, Self::step);
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if observe {
            runtime.observe_animation_prefab_commits::<Self>(Self::apply_prefab_commits);
        }
        true
    }

    pub(crate) fn sample_controllers(
        &mut self,
        player: Option<AnimationControllerSample>,
        spatial: impl Fn(&str) -> Option<AnimationControllerSample>,
        planar_speed: impl Fn(&str) -> Option<f32>,
    ) {
        for entry in &mut self.entries {
            entry.motion = match &entry.controller {
                Controller::None => None,
                Controller::Player => player,
                Controller::Spatial(body) => spatial(body),
                Controller::Planar(body) => {
                    planar_speed(body).map(|speed| AnimationControllerSample::Planar { speed })
                }
            };
        }
    }

    fn step(
        &mut self,
        dt: f32,
        actions: &PlayerActions,
        values: &BTreeMap<String, GameplayValue>,
        properties: &mut AnimationProperties,
    ) {
        for entry in self.entries.iter_mut().chain(&mut self.spawned) {
            let owner = entry.property_owner.as_ref();
            let previous = entry.animator.state_index();
            let instance = owner
                .filter(|owner| owner.inputs.has_overrides())
                .map(|owner| {
                    properties
                        .get_mut(&owner.entity)
                        .expect("live animation property instance")
                });
            entry.animator.step_with_properties(
                dt,
                |action| actions.pressed(action),
                |name| values.get(name),
                entry.motion,
                instance.as_deref(),
            );
            if let Some(owner) = owner
                && previous != entry.animator.state_index()
            {
                let instance = match instance {
                    Some(instance) => instance,
                    None => properties
                        .get_mut(&owner.entity)
                        .expect("live animation property instance"),
                };
                instance.state.clone_from(entry.animator.state_name());
            }
        }
    }

    pub(crate) fn poses(
        &self,
    ) -> impl Iterator<Item = (AnimationTarget, AnimationMachinePose)> + '_ {
        self.entries
            .iter()
            .chain(&self.spawned)
            .map(|entry| (entry.target, entry.animator.pose()))
    }

    pub(crate) fn state(&self, entity: &str) -> Option<(String, f32)> {
        let state = self.snapshot(entity)?;
        Some((state.state.to_owned(), state.seconds))
    }

    pub(crate) fn snapshot(&self, entity: &str) -> Option<AnimationMachineSnapshot<'_>> {
        Some(self.entry(entity)?.animator.snapshot())
    }

    fn entry(&self, entity: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .chain(&self.spawned)
            .find(|entry| entry.entity == entity)
    }

    pub(crate) fn inspect_with_inputs<'a, R>(
        &'a self,
        entity: &str,
        properties: &'a AnimationProperties,
        inspect: impl FnOnce(AnimationMachineSnapshot<'a>, Option<&'a EntityAnimationProperties>) -> R,
    ) -> Option<R> {
        let entry = self.entry(entity)?;
        Some(entry.inspect_with_inputs(properties, inspect))
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn inspect_spawned_with_inputs<'a, R>(
        &'a self,
        entity: EntityId,
        properties: &'a AnimationProperties,
        inspect: impl FnOnce(AnimationMachineSnapshot<'a>, Option<&'a EntityAnimationProperties>) -> R,
    ) -> Option<R> {
        let entry = self.spawned_entry(entity)?;
        entry.animator.initial_properties()?;
        Some(entry.inspect_with_inputs(properties, inspect))
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn spawned_direct_clip(&self, entity: EntityId) -> Option<SpawnedClipSnapshot<'_>> {
        let entry = self.spawned_entry(entity)?;
        if entry.animator.initial_properties().is_some() {
            return None;
        }
        let state = entry.animator.snapshot();
        Some(SpawnedClipSnapshot {
            index: entry.animator.pose().current.clip,
            name: Some(state.state),
            seconds: state.seconds,
            progress: state.clip_progress,
        })
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    fn spawned_entry(&self, entity: EntityId) -> Option<&Entry> {
        self.spawned.get(*self.spawned_indices.get(&entity)?)
    }

    pub(crate) fn report(&self) -> Result<serde_json::Value> {
        #[derive(Serialize)]
        struct Row<'a> {
            entity: &'a str,
            #[serde(flatten)]
            snapshot: AnimationMachineSnapshot<'a>,
        }
        let rows = self
            .entries
            .iter()
            .chain(&self.spawned)
            .map(|entry| Row {
                entity: &entry.entity,
                snapshot: entry.animator.snapshot(),
            })
            .collect::<Vec<_>>();
        Ok(serde_json::to_value(rows)?)
    }
}
