use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use zeph_asset::AssetId;

use crate::{
    ANIMATION_COMPONENT_ID, ANIMATION_STATE_FIELD, AnimationInputValue, Entity, Project,
    components::{ComponentRecord, LUAU_SCRIPT_ID, WASM_SCRIPT_ID},
    prefab::ResolvedPrefabLibrary,
    script_properties::split_override_key,
};

use super::EditSession;

pub fn animation_state_field() -> Value {
    json!({
        "id": ANIMATION_STATE_FIELD,
        "component": ANIMATION_COMPONENT_ID,
        "label": "Active state",
        "kind": "string",
        "description": "The active state name of this entity's animation graph during fixed update.",
        "read": true,
        "write": false,
    })
}

pub fn animation_input_field(id: &str, value: AnimationInputValue) -> Value {
    json!({
        "id": id,
        "component": ANIMATION_COMPONENT_ID,
        "label": id,
        "kind": match value {
            AnimationInputValue::Toggle(_) => "toggle",
            AnimationInputValue::Number(_) => "number",
        },
        "default": value,
        "description": "An instance-local transition input declared by this entity's animation graph.",
        "read": true,
        "write": true,
    })
}

pub(super) fn describe_type(entry: &mut Value) {
    entry["referenced_component"] = json!(ANIMATION_COMPONENT_ID);
    entry["referenced_fields"] = json!([animation_state_field()]);
    entry["referenced_fields_dynamic"] = json!({
        "source": "graph_inputs",
        "kinds": ["toggle", "number"],
        "read": true,
        "write": true,
    });
}

pub(super) fn describe_entity(snapshot: &mut Value, project: &Project, entity: &Entity) {
    let machine = match project.animation_machine(entity) {
        Ok(Some(machine)) => machine,
        Ok(None) => return,
        Err(error) => {
            snapshot["animation_graph_error"] = json!(format!("{error:#}"));
            return;
        }
    };
    snapshot["referenced_component"] = json!(ANIMATION_COMPONENT_ID);
    snapshot["referenced_fields"] = Value::Array(
        std::iter::once(animation_state_field())
            .chain(
                machine
                    .inputs
                    .iter()
                    .map(|(id, &value)| animation_input_field(id, value)),
            )
            .collect(),
    );
    snapshot["animation_graph"] = json!({
        "asset": entity.components.animation_graph_binding().map(|binding| &binding.graph),
        "initial_state": machine.initial,
        "states": machine.states,
        "transitions": machine.transitions,
    });
}

impl EditSession {
    pub fn assigned_animation_fields(
        &self,
        scene: &str,
        script: &AssetId,
    ) -> BTreeMap<String, Vec<Value>> {
        let project = self.project();
        let mut choices = BTreeMap::new();
        if let Ok((_, scene)) = super::super::prefabs::authored(project, scene) {
            append_fields(project, &scene.entities, script, &mut choices);
        }
        let library = project.prefabs();
        if library.values().any(|prefab| {
            prefab
                .entities
                .iter()
                .any(|entity| active_script(entity, script).is_some())
        }) && let Ok(expanded) = ResolvedPrefabLibrary::new(library)
        {
            let mut fallback = BTreeMap::new();
            for id in library.keys() {
                if let Ok(entities) = expanded.entities(id) {
                    append_fields(project, entities, script, &mut fallback);
                }
            }
            for (field, schemas) in fallback {
                choices.entry(field).or_insert(schemas);
            }
        }
        choices
    }
}

fn active_script<'a>(owner: &'a Entity, script: &AssetId) -> Option<&'a ComponentRecord> {
    let components = &owner.components;
    if components
        .active_luau()
        .is_some_and(|(source, _)| source == script)
    {
        components.get(LUAU_SCRIPT_ID)
    } else if components.active_wasm() == Some(script) {
        components.get(WASM_SCRIPT_ID)
    } else {
        None
    }
}

fn append_fields(
    project: &Project,
    entities: &[Entity],
    script: &AssetId,
    choices: &mut BTreeMap<String, Vec<Value>>,
) {
    let mut references = BTreeSet::new();
    for owner in entities {
        let Some(component) = active_script(owner, script) else {
            continue;
        };
        for (key, value) in component.fields() {
            if let Some((source, field)) = split_override_key(key)
                && source == script.as_str()
                && value["type"] == "entity"
                && let Some(target) = value["value"].as_str()
            {
                references.insert((field, target));
            }
        }
    }
    if references.is_empty() {
        return;
    }
    let entities: BTreeMap<_, _> = entities
        .iter()
        .map(|entity| (entity.id.as_str(), entity))
        .collect();
    for (field, entity) in references {
        let Some(entity) = entities.get(entity) else {
            continue;
        };
        let Ok(Some(machine)) = project.animation_machine(entity) else {
            continue;
        };
        let fields = choices.entry(field.to_owned()).or_default();
        for (id, &value) in &machine.inputs {
            let schema = animation_input_field(id, value);
            if !fields.contains(&schema) {
                fields.push(schema);
            }
        }
    }
}
