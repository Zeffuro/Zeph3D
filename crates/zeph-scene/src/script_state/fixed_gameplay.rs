use std::{cell::Cell, collections::BTreeMap};

use anyhow::{Context, Result, ensure};
use glam::Vec3;
use zeph_ecs::{Component, EntityId, WriteQuery};
use zeph_gameplay::GameplayValue;
use zeph_input::PlayerActions;
use zeph_schedule::{Access, SystemContext, SystemError};

use super::{AnimationProperties, Runtime, ScriptState};
use crate::Pose;

#[cfg(test)]
mod tests;

thread_local! {
    // Prepared queries are thread-bound. Take the scratch storage only for the write pass.
    static POSE_WRITES: Cell<WriteQuery<Pose>> = Cell::default();
}

struct Observer<T> {
    state: T,
    input: PlayerActions,
    effects: FixedGameplayEffects,
}

type SampleAnimation<T> =
    fn(&mut T, f32, &PlayerActions, &BTreeMap<String, GameplayValue>, &mut AnimationProperties);
type Drive<T> =
    fn(&mut T, f32, &PlayerActions, &BTreeMap<String, GameplayValue>, &mut FixedGameplayEffects);

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) type PrefabCommitObserver =
    Box<dyn Fn(&mut zeph_schedule::Resources, std::ops::Range<usize>) + Send + Sync>;

#[derive(Default)]
pub struct FixedGameplayEffects {
    writes: Vec<(String, GameplayValue)>,
    translations: Vec<(EntityId, Vec3)>,
}

impl FixedGameplayEffects {
    pub fn set_value(&mut self, name: &str, value: GameplayValue) {
        self.writes.push((name.to_owned(), value));
    }

    pub fn set_translation(&mut self, entity: EntityId, translation: Vec3) {
        self.translations.push((entity, translation));
    }

    fn apply(&mut self, context: &mut SystemContext<'_>) -> Result<()> {
        if !self.writes.is_empty() {
            let mut state = context.resources.get_mut::<ScriptState>()?;
            for (name, value) in &self.writes {
                let current = state
                    .values
                    .get(name)
                    .with_context(|| format!("undeclared gameplay variable {name:?}"))?;
                ensure!(
                    value.is_valid() && value.type_label() == current.type_label(),
                    "incompatible fixed gameplay value for {name:?}"
                );
            }
            for (name, value) in self.writes.drain(..) {
                *state
                    .values
                    .get_mut(&name)
                    .expect("validated gameplay variable") = value;
            }
        }
        let translations = self.translations.drain(..);
        if translations.len() >= 8 {
            let mut query = POSE_WRITES.take();
            let result = context.components.try_update(
                &mut query,
                translations,
                Pose::set_fixed_translation,
            );
            POSE_WRITES.set(query);
            return result;
        }
        for (entity, translation) in translations {
            context
                .components
                .get_mut::<Pose>(entity)?
                .set_fixed_translation(translation)?;
        }
        Ok(())
    }
}

impl Runtime {
    /// Deliver only this tick's committed events to an installed fixed gameplay owner.
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub fn observe_animation_prefab_commits<T: Component>(
        &mut self,
        apply: fn(&mut T, &[crate::prefab_spawn::PrefabSpawnEvent], &mut AnimationProperties),
    ) {
        self.prefab_commit_observer = Some(Box::new(move |resources, range| {
            resources
                .with_pair_mut(|script: &mut ScriptState, observer: &mut Observer<T>| {
                    apply(
                        &mut observer.state,
                        script.prefab_spawns.events(range),
                        &mut script.animation,
                    );
                })
                .expect("installed fixed prefab observer");
        }));
    }

    fn insert_fixed_gameplay<T: Component>(&mut self, state: T) {
        self.ensure_script_state();
        self.resources.insert(Observer {
            state,
            input: PlayerActions::default(),
            effects: FixedGameplayEffects::default(),
        });
    }

    pub fn track_fixed_animation<T: Component>(
        &mut self,
        name: &'static str,
        state: T,
        properties: AnimationProperties,
        sample: SampleAnimation<T>,
    ) {
        self.insert_fixed_gameplay(state);
        self.resources
            .get_mut::<ScriptState>()
            .expect("installed fixed script state")
            .animation = properties;
        self.add_fixed_system(
            name,
            Access::new()
                .write_resource::<ScriptState>()
                .write_resource::<Observer<T>>(),
            move |context| {
                let dt = context.time().delta_seconds as f32;
                context
                    .resources
                    .with_write_pair::<ScriptState, Observer<T>, _>(|script, observer| {
                        let input = std::mem::take(&mut observer.input);
                        sample(
                            &mut observer.state,
                            dt,
                            &input,
                            &script.values,
                            &mut script.animation,
                        );
                    })
            },
        );
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub fn discard_fixed_animation_properties(&mut self, entities: &[EntityId]) {
        if let Some(mut script) = self.resources.get_mut::<ScriptState>() {
            for entity in entities {
                script.animation.remove(entity);
            }
        }
    }

    pub fn drive_fixed_gameplay<T: Component>(
        &mut self,
        name: &'static str,
        state: T,
        drive: Drive<T>,
    ) {
        self.insert_fixed_gameplay(state);
        self.add_fixed_system(
            name,
            Access::new()
                .write::<Pose>()
                .write_resource::<ScriptState>()
                .write_resource::<Observer<T>>(),
            move |context| {
                let dt = context.time().delta_seconds as f32;
                let mut effects = context
                    .resources
                    .with_read_write::<ScriptState, Observer<T>, _>(|values, observer| {
                        let input = std::mem::take(&mut observer.input);
                        let mut effects = std::mem::take(&mut observer.effects);
                        drive(
                            &mut observer.state,
                            dt,
                            &input,
                            &values.values,
                            &mut effects,
                        );
                        effects
                    })?;
                effects
                    .apply(context)
                    .map_err(|error| SystemError::Execution(error.into_boxed_dyn_error()))?;
                context.resources.get_mut::<Observer<T>>()?.effects = effects;
                Ok(())
            },
        );
    }

    pub fn set_fixed_gameplay_input<T: Component>(&mut self, input: &PlayerActions) {
        if let Some(mut observer) = self.resources.get_mut::<Observer<T>>() {
            observer.input.clone_from(input);
        }
    }

    pub fn read_fixed_gameplay<T: Component, R>(&self, read: impl FnOnce(&T) -> R) -> Option<R> {
        self.resources
            .get::<Observer<T>>()
            .map(|observer| read(&observer.state))
    }

    pub fn read_fixed_animation<T: Component, R>(
        &self,
        read: impl FnOnce(&T, &AnimationProperties) -> R,
    ) -> Option<R> {
        let observer = self.resources.get::<Observer<T>>()?;
        let scripts = self.resources.get::<ScriptState>()?;
        Some(read(&observer.state, &scripts.animation))
    }

    pub fn update_fixed_gameplay<T: Component>(&mut self, update: impl FnOnce(&mut T)) {
        if let Some(mut observer) = self.resources.get_mut::<Observer<T>>() {
            update(&mut observer.state);
        }
    }
}
