use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_gameplay::{GameplayValue, valid_gameplay_reference};

use crate::{
    BehaviorCondition, BehaviorStateMachine, CharacterTriggerPhase,
    behavior_machine::BehaviorTransition, components::validate_entity_reference_path,
};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BehaviorGraphBinding {
    pub graph: AssetId,
    #[serde(
        default,
        deserialize_with = "crate::recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub sensors: BTreeMap<String, String>,
    #[serde(
        default,
        deserialize_with = "crate::recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub variables: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BehaviorGraphSlots {
    pub sensors: BTreeMap<String, Vec<CharacterTriggerPhase>>,
    pub variables: BTreeMap<String, GameplayValue>,
}

impl BehaviorGraphSlots {
    pub fn of(definition: &BehaviorStateMachine) -> Result<Self> {
        definition.validate()?;
        let mut slots = Self::default();
        for (sensor, phase) in definition.trigger_references() {
            let phases = slots.sensors.entry(sensor.to_owned()).or_default();
            if !phases.contains(&phase) {
                phases.push(phase);
            }
        }
        if let Some(output) = &definition.state_variable {
            slots.variables.insert(
                output.clone(),
                GameplayValue::Text(definition.initial.clone()),
            );
        }
        for condition in definition
            .transitions
            .iter()
            .flat_map(BehaviorTransition::conditions)
        {
            if let BehaviorCondition::Equals { variable, value } = condition {
                slots
                    .variables
                    .entry(variable.clone())
                    .or_insert_with(|| value.clone());
            }
        }
        for write in definition.states.iter().flat_map(|state| &state.on_enter) {
            slots
                .variables
                .entry(write.variable.clone())
                .or_insert_with(|| write.value.clone());
        }
        definition.validate_values(&slots.variables)?;
        Ok(slots)
    }
}

impl BehaviorGraphBinding {
    pub fn validate(&self) -> Result<()> {
        validate_graph_id(&self.graph)?;
        for (slot, target) in &self.sensors {
            validate_entity_reference_path(slot)
                .with_context(|| format!("invalid gameplay graph sensor slot {slot:?}"))?;
            validate_entity_reference_path(target).with_context(|| {
                format!("invalid gameplay graph sensor target {target:?} for slot {slot:?}")
            })?;
        }
        for (slot, target) in &self.variables {
            ensure!(
                valid_gameplay_reference(slot.as_bytes())
                    && valid_gameplay_reference(target.as_bytes()),
                "gameplay graph variable mapping {slot:?} to {target:?} needs valid references"
            );
        }
        Ok(())
    }

    pub fn identity(graph: AssetId, definition: &BehaviorStateMachine) -> Result<Self> {
        validate_graph_id(&graph)?;
        let slots = BehaviorGraphSlots::of(definition)?;
        Ok(Self {
            graph,
            sensors: slots
                .sensors
                .into_keys()
                .map(|name| (name.clone(), name))
                .collect(),
            variables: slots
                .variables
                .into_keys()
                .map(|name| (name.clone(), name))
                .collect(),
        })
    }

    pub fn resolve(&self, definition: &BehaviorStateMachine) -> Result<BehaviorStateMachine> {
        self.validate()?;
        let slots = BehaviorGraphSlots::of(definition)?;
        validate_mappings("sensor", &self.sensors, &slots.sensors)?;
        validate_mappings("variable", &self.variables, &slots.variables)?;

        let mut machine = definition.clone();
        machine.remap_triggers(|slot| self.sensors.get(slot).cloned());
        if let Some(output) = &mut machine.state_variable {
            *output = self.variables[output.as_str()].clone();
        }
        for condition in machine.transitions.iter_mut().flat_map(|transition| {
            std::iter::once(&mut transition.when).chain(&mut transition.also)
        }) {
            if let BehaviorCondition::Equals { variable, .. } = condition {
                *variable = self.variables[variable.as_str()].clone();
            }
        }
        for write in machine
            .states
            .iter_mut()
            .flat_map(|state| &mut state.on_enter)
        {
            write.variable = self.variables[write.variable.as_str()].clone();
        }
        machine.validate()?;
        let mapped_values = slots
            .variables
            .into_iter()
            .map(|(slot, value)| (self.variables[&slot].clone(), value))
            .collect();
        machine.validate_values(&mapped_values)?;
        Ok(machine)
    }
}

fn validate_mappings<T>(
    kind: &str,
    mappings: &BTreeMap<String, String>,
    slots: &BTreeMap<String, T>,
) -> Result<()> {
    for slot in slots.keys() {
        ensure!(
            mappings.contains_key(slot),
            "unmapped gameplay graph {kind} slot {slot:?}"
        );
    }
    for slot in mappings.keys() {
        ensure!(
            slots.contains_key(slot),
            "unknown gameplay graph {kind} slot {slot:?}"
        );
    }
    Ok(())
}

pub(crate) fn validate_graph_id(id: &AssetId) -> Result<()> {
    ensure!(
        id.as_str().starts_with("behavior-graph/"),
        "gameplay graph asset ID {id} must start with behavior-graph/"
    );
    Ok(())
}
