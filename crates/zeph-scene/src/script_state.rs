use std::{
    collections::{BTreeMap, HashMap},
    ops::Deref,
};

use anyhow::{Result, ensure};
use zeph_gameplay::{
    GAME_VARIABLE_PREFIX, GameplayValue, GameplayValueAction, MAX_GAMEPLAY_TEXT_BYTES,
    UiWidgetState, UiWidgetStates, properties::EntityAnimationProperties, qualified_game_variables,
    valid_gameplay_name,
};

use crate::{EntityId, Runtime};

mod fixed_gameplay;
mod outlines;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(super) use outlines::ScriptOutlines;
mod ui_events;
mod world_selection;
pub use fixed_gameplay::FixedGameplayEffects;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) use fixed_gameplay::PrefabCommitObserver;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) use world_selection::WorldSelectionIds;

pub type AnimationProperties = HashMap<EntityId, EntityAnimationProperties>;

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(super) struct ScriptFault {
    pub source: Option<std::sync::Arc<str>>,
    pub message: std::sync::OnceLock<String>,
}

#[derive(Default)]
pub(super) struct ScriptState {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) hierarchy: crate::script_properties::TransformHierarchy,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) reference_updates: crate::entity_references::ReferenceUpdates,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) runtime_entities: crate::raycasts::RuntimeEntityState,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) prefab_spawns: crate::prefab_spawn::SpawnState,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) trigger_events: crate::trigger_events::TriggerEvents,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) visual_pointer_events: Option<crate::visual_pointer_events::PointerEvents>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) world_selection: Option<world_selection::WorldSelectionState>,
    pub(super) outlines: outlines::ScriptOutlines,
    pub(super) animation: AnimationProperties,
    pub(super) values: BTreeMap<String, GameplayValue>,
    pub(super) widgets: ScriptWidgets,
    pub(super) ui_events: ui_events::UiEvents,
    #[cfg(feature = "luau")]
    pub(super) triggers: Vec<zeph_luau::TriggerEvent>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) input: Option<zeph_input::InputFrame>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    input_tick: Option<u64>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) catalog: Option<zeph_gameplay::GameplayCatalog>,
    #[cfg(feature = "luau")]
    pub(super) camera: Option<crate::script_camera::ScriptCamera>,
    #[cfg(feature = "luau")]
    pub(super) luau: Vec<crate::entity_luau::Attachment>,
    #[cfg(feature = "wasm")]
    pub(super) wasm: Vec<crate::entity_wasm::Attachment>,
}

impl ScriptState {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) fn begin_input_tick(&mut self, tick: u64) {
        if let Some(input) = &mut self.input {
            if self.input_tick.is_some_and(|previous| previous != tick) {
                input.clear_edges();
            }
            self.input_tick = Some(tick);
        }
    }
}

#[derive(Default)]
pub(super) struct ScriptWidgets {
    pub states: UiWidgetStates,
    revision: u64,
}

impl ScriptWidgets {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub fn apply(&mut self, writes: zeph_gameplay::UiWidgetPatches) {
        let mut changed = false;
        for (name, patch) in writes {
            changed |= patch.apply(self.states.get_mut(&name).expect("validated widget target"));
        }
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
    }
}

struct UiWidgetValues<T>(T);

impl<T: Deref<Target = ScriptState>> Deref for UiWidgetValues<T> {
    type Target = UiWidgetStates;

    fn deref(&self) -> &Self::Target {
        &self.0.widgets.states
    }
}

struct GameplayValues<T>(T);

impl<T: Deref<Target = ScriptState>> Deref for GameplayValues<T> {
    type Target = BTreeMap<String, GameplayValue>;

    fn deref(&self) -> &Self::Target {
        &self.0.values
    }
}

pub fn validate_gameplay_values(values: &BTreeMap<String, GameplayValue>) -> Result<()> {
    ensure!(
        values.len() <= 32,
        "a scope can declare up to 32 gameplay variables"
    );
    for (name, value) in values {
        ensure!(
            valid_gameplay_name(name.as_bytes()),
            "invalid gameplay variable name {name:?}"
        );
        ensure!(
            value.is_valid(),
            "gameplay text {name:?} must have at most {MAX_GAMEPLAY_TEXT_BYTES} printable ASCII bytes"
        );
    }
    Ok(())
}

impl Runtime {
    pub fn script_basis_owners(&self) -> Vec<EntityId> {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if let Some(state) = self.resources.get::<ScriptState>() {
            let mut owners = Vec::new();
            #[cfg(feature = "luau")]
            owners.extend(
                state
                    .luau
                    .iter()
                    .filter(|attachment| attachment.script.may_write_entity_basis())
                    .map(|attachment| attachment.entity),
            );
            #[cfg(feature = "wasm")]
            owners.extend(
                state
                    .wasm
                    .iter()
                    .filter(|attachment| attachment.plugin.may_write_entity_basis())
                    .map(|attachment| attachment.entity),
            );
            return owners;
        }
        Vec::new()
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub fn set_script_catalog(&mut self, catalog: zeph_gameplay::GameplayCatalog) {
        if !catalog.is_empty() {
            self.ensure_script_state();
        }
        if let Some(mut state) = self.resources.get_mut::<ScriptState>() {
            let catalog = (!catalog.is_empty()).then_some(catalog);
            #[cfg(feature = "wasm")]
            for attachment in &mut state.wasm {
                attachment.plugin.set_gameplay_catalog(catalog.as_ref());
            }
            state.catalog = catalog;
        }
    }

    /// Supply input for attached scripts. The next fixed tick consumes the edges
    /// after every attachment has seen them. Held state stays until replaced.
    pub fn set_script_input(&mut self, input: Option<zeph_input::InputFrame>) {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if let Some(mut state) = self.resources.get_mut::<ScriptState>() {
            state.input = input;
            state.input_tick = None;
        }
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        let _ = input;
    }

    pub fn update_ui_widget(
        &mut self,
        name: &str,
        update: impl FnOnce(&mut UiWidgetState),
    ) -> Result<bool> {
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .ok_or_else(|| anyhow::anyhow!("scene has no named widgets"))?;
        let widgets = &mut state.widgets;
        let current = widgets
            .states
            .get_mut(name)
            .ok_or_else(|| anyhow::anyhow!("unknown UI widget {name:?}"))?;
        let previous = *current;
        update(current);
        let changed = *current != previous;
        if changed {
            widgets.revision = widgets.revision.wrapping_add(1);
        }
        Ok(changed)
    }

    pub fn set_initial_ui_widgets(&mut self, states: UiWidgetStates) -> Result<()> {
        ensure!(
            !self.fixed_started,
            "UI widget targets must be set before the first fixed update"
        );
        self.ensure_script_state();
        let mut state = self.resources.get_mut::<ScriptState>().unwrap();
        state.widgets.states = states;
        state.widgets.revision = state.widgets.revision.wrapping_add(1);
        Ok(())
    }

    pub fn ui_widget_states(&self) -> Option<(u64, impl Deref<Target = UiWidgetStates> + '_)> {
        let state = self.resources.get::<ScriptState>()?;
        (!state.widgets.states.is_empty()).then(|| (state.widgets.revision, UiWidgetValues(state)))
    }

    pub(super) fn ensure_script_state(&mut self) {
        if self.resources.get::<ScriptState>().is_none() {
            self.resources.insert(ScriptState::default());
        }
    }

    pub fn set_initial_gameplay_values(
        &mut self,
        values: BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        self.set_scoped_gameplay_values(values, &BTreeMap::new())
    }

    pub fn set_scoped_gameplay_values(
        &mut self,
        mut values: BTreeMap<String, GameplayValue>,
        game_values: &BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        validate_gameplay_values(&values)?;
        validate_gameplay_values(game_values)?;
        values.extend(qualified_game_variables(game_values));
        self.ensure_script_state();
        self.resources.get_mut::<ScriptState>().unwrap().values = values;
        Ok(())
    }

    pub fn continue_gameplay_from(&mut self, previous: &Self) {
        self.continue_gameplay_from_where(previous, |_| true);
    }

    pub fn continue_gameplay_from_where(&mut self, previous: &Self, copy: impl Fn(&str) -> bool) {
        let Some(previous) = previous.resources.get::<ScriptState>() else {
            return;
        };
        let Some(mut current) = self.resources.get_mut::<ScriptState>() else {
            return;
        };
        for (name, value) in &mut current.values {
            if name.starts_with(GAME_VARIABLE_PREFIX)
                && copy(name)
                && let Some(previous) = previous.values.get(name)
                && std::mem::discriminant(value) == std::mem::discriminant(previous)
            {
                value.clone_from(previous);
            }
        }
    }

    pub fn restore_gameplay_variables(
        &mut self,
        values: BTreeMap<String, GameplayValue>,
    ) -> Result<()> {
        validate_gameplay_values(&values)?;
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .ok_or_else(|| anyhow::anyhow!("scene has no gameplay variables"))?;
        let values = values
            .into_iter()
            .map(|(name, value)| (format!("{GAME_VARIABLE_PREFIX}{name}"), value))
            .collect::<Vec<_>>();
        for (name, value) in &values {
            ensure!(
                state
                    .values
                    .get(name)
                    .is_some_and(|current| current.type_label() == value.type_label()),
                "incompatible live game variable {name:?}"
            );
        }
        state.values.extend(values);
        Ok(())
    }

    pub fn gameplay_integer_snapshot(&self) -> Option<BTreeMap<String, i32>> {
        let values = self
            .gameplay_values()?
            .iter()
            .filter_map(|(name, value)| Some((name.clone(), value.integer()?)))
            .collect::<BTreeMap<_, _>>();
        (!values.is_empty()).then_some(values)
    }

    pub fn gameplay_integer(&self, name: &str) -> Option<i32> {
        self.gameplay_values()?.get(name)?.integer()
    }

    pub fn gameplay_values(
        &self,
    ) -> Option<impl Deref<Target = BTreeMap<String, GameplayValue>> + '_> {
        let state = self.resources.get::<ScriptState>()?;
        (!state.values.is_empty()).then_some(GameplayValues(state))
    }

    pub fn gameplay_value(&self, name: &str) -> Option<GameplayValue> {
        self.gameplay_values()?.get(name).cloned()
    }

    pub fn apply_gameplay_action(
        &mut self,
        name: &str,
        action: &GameplayValueAction,
    ) -> Result<()> {
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .ok_or_else(|| anyhow::anyhow!("scene has no gameplay variables"))?;
        let current = state
            .values
            .get_mut(name)
            .ok_or_else(|| anyhow::anyhow!("undeclared gameplay variable {name:?}"))?;
        ensure!(
            action.apply(current),
            "incompatible action for gameplay variable {name:?}"
        );
        Ok(())
    }

    #[cfg(feature = "luau")]
    pub fn publish_script_trigger_events<'a>(
        &mut self,
        events: impl IntoIterator<Item = (&'a str, &'static str)>,
    ) {
        if self.has_luau_gameplay() {
            self.resources
                .get_mut::<ScriptState>()
                .unwrap()
                .triggers
                .extend(
                    events
                        .into_iter()
                        .map(|(trigger, phase)| zeph_luau::TriggerEvent {
                            trigger: trigger.into(),
                            phase,
                        }),
                );
        }
    }
}
