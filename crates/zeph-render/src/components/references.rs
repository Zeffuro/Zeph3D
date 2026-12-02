use std::{fmt, sync::Arc};

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use zeph_asset::AssetId;

use crate::{
    EntityVisual,
    entity_scene::validate_entity_id,
    prefab::MAX_NESTING_DEPTH,
    script_properties::{ScriptValue, split_override_key},
};

use super::{
    AuthoredComponent, BEHAVIOR_STATE_MACHINE_LABEL, ComponentDescriptor, ComponentField,
    ComponentFieldKind, ComponentRecord, ComponentSet, ComponentValue, DecodedComponent,
    LUAU_SCRIPT_ID, WASM_SCRIPT_ID,
};

pub const SHARED_VISUAL_ID: &str = "zeph/shared-visual";
const MESH_NAMESPACE: &str = "mesh";

const MESH_FIELD: ComponentField = ComponentField {
    id: "mesh_asset",
    label: "Mesh",
    kind: ComponentFieldKind::Asset {
        namespace: MESH_NAMESPACE,
    },
    default: ComponentValue::Unset,
};

const ENTITY_FIELD: ComponentField = ComponentField {
    id: "source_entity",
    label: "Source entity",
    kind: ComponentFieldKind::Entity,
    default: ComponentValue::Unset,
};

pub(super) const SHARED_VISUAL_DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: SHARED_VISUAL_ID,
    version: 2,
    label: "Shared Visual",
    fields: &[MESH_FIELD, ENTITY_FIELD],
    decode: decode_shared_visual,
    migrate_from: Some(migrate_shared_visual),
};

pub(super) const SHARED_VISUAL_V1: ComponentDescriptor = ComponentDescriptor {
    version: 1,
    fields: &[LEGACY_MESH_FIELD, LEGACY_ENTITY_FIELD],
    decode: decode_legacy_shared_visual,
    migrate_from: None,
    ..SHARED_VISUAL_DESCRIPTOR
};

const LEGACY_MESH_FIELD: ComponentField = ComponentField {
    id: "mesh",
    ..MESH_FIELD
};

const LEGACY_ENTITY_FIELD: ComponentField = ComponentField {
    id: "entity",
    ..ENTITY_FIELD
};

pub(super) fn shared_visual_field_id(version: u32, field: &str) -> &str {
    match (version, field) {
        (1, "mesh_asset") => LEGACY_MESH_FIELD.id,
        (1, "source_entity") => LEGACY_ENTITY_FIELD.id,
        (2, "mesh") => MESH_FIELD.id,
        (2, "entity") => ENTITY_FIELD.id,
        _ => field,
    }
}

fn migrate_shared_visual(record: &mut AuthoredComponent) -> bool {
    if record.version != SHARED_VISUAL_V1.version {
        return false;
    }
    for (old, new) in [
        (LEGACY_MESH_FIELD.id, MESH_FIELD.id),
        (LEGACY_ENTITY_FIELD.id, ENTITY_FIELD.id),
    ] {
        if let Some(value) = record.fields.remove(old) {
            record.fields.insert(new.to_owned(), value);
        }
    }
    true
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct SharedVisual {
    visual: Option<EntityVisual>,
    source: Option<String>,
}

fn decode_shared_visual(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    decode_references(fields, &MESH_FIELD, &ENTITY_FIELD)
}

fn decode_legacy_shared_visual(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    decode_references(fields, &LEGACY_MESH_FIELD, &LEGACY_ENTITY_FIELD)
}

fn decode_references(
    fields: &Map<String, Value>,
    mesh: &ComponentField,
    entity: &ComponentField,
) -> Result<DecodedComponent> {
    let mut shared = SharedVisual::default();
    for (id, value) in fields {
        match id.as_str() {
            id if id == mesh.id => {
                shared.visual =
                    mesh.decode_asset(value, MESH_NAMESPACE)?
                        .map(|asset| EntityVisual::Mesh {
                            asset,
                            material: None,
                        });
            }
            id if id == entity.id => {
                shared.source = entity.decode_entity_reference(value)?.map(str::to_owned);
            }
            _ => anyhow::bail!("unknown field {id:?}; use {} or {}", mesh.id, entity.id),
        }
    }
    Ok(DecodedComponent::SharedVisual(Arc::new(shared)))
}

impl ComponentField {
    fn reference<'a>(&self, value: &'a Value, kind: &str) -> Result<Option<&'a str>> {
        if value.is_null() {
            return Ok(None);
        }
        let id = self.id;
        value
            .as_str()
            .map(Some)
            .with_context(|| format!("field {id:?} must be a {kind} ID or null"))
    }

    pub(super) fn decode_asset(&self, value: &Value, namespace: &str) -> Result<Option<AssetId>> {
        let Some(reference) = self.reference(value, "asset")? else {
            return Ok(None);
        };
        let id = self.id;
        let asset =
            AssetId::parse(reference).map_err(|error| anyhow::anyhow!("field {id:?}: {error}"))?;
        ensure!(
            asset
                .as_str()
                .split_once('/')
                .is_some_and(|(prefix, _)| prefix == namespace),
            "field {id:?} asset ID must start with {namespace}/"
        );
        Ok(Some(asset))
    }

    pub(super) fn decode_entity_reference<'a>(&self, value: &'a Value) -> Result<Option<&'a str>> {
        let Some(reference) = self.reference(value, "entity")? else {
            return Ok(None);
        };
        validate_entity_reference_path(reference)
            .map_err(|error| anyhow::anyhow!("field {:?}: {error}", self.id))?;
        Ok(Some(reference))
    }
}

pub(crate) fn validate_entity_reference_path(reference: &str) -> Result<()> {
    // Prefab templates can refer to a nested member before expansion yields a scene ID.
    for (index, part) in reference.split('/').enumerate() {
        ensure!(
            index < MAX_NESTING_DEPTH,
            "entity path exceeds {MAX_NESTING_DEPTH} segments"
        );
        validate_entity_id(part)?;
    }
    Ok(())
}

pub(crate) struct EntityReference<'a> {
    field: &'a str,
    pub(crate) target: &'a str,
    component: Option<&'static str>,
}

impl EntityReference<'_> {
    pub(crate) fn allows_self(&self) -> bool {
        self.component.is_none() || self.component == Some(BEHAVIOR_STATE_MACHINE_LABEL)
    }

    fn with_target(&self, target: String) -> Result<Value> {
        if self.component.is_some() {
            Ok(Value::String(target))
        } else {
            Ok(serde_json::to_value(ScriptValue::Entity(Some(target)))?)
        }
    }
}

impl fmt::Display for EntityReference<'_> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.component {
            Some("Shared Visual") => write!(output, "Shared Visual source"),
            Some(component) => write!(output, "{component} field {:?}", self.field),
            None => match split_override_key(self.field) {
                Some((source, name)) => {
                    write!(output, "script property {name:?} in {source:?} target")
                }
                None => write!(output, "script property {:?} target", self.field),
            },
        }
    }
}

impl ComponentRecord {
    pub(crate) fn behavior_graph_binding(&self) -> Option<&crate::BehaviorGraphBinding> {
        match &self.decoded {
            DecodedComponent::BehaviorGraphBinding(binding, _) => Some(binding),
            _ => None,
        }
    }

    pub(crate) fn with_behavior_graph_binding(
        &self,
        binding: &crate::BehaviorGraphBinding,
    ) -> Result<Self> {
        ensure!(
            self.behavior_graph_binding().is_some(),
            "component must already use a gameplay graph"
        );
        let Value::Object(fields) = serde_json::to_value(binding)? else {
            unreachable!("gameplay graph binding serializes to a struct")
        };
        let mut authored = self.authored.as_ref().clone();
        authored.fields = fields;
        ComponentRecord::new(authored)
    }

    pub(super) fn behavior_state_machine(&self) -> Option<&crate::BehaviorStateMachine> {
        match &self.decoded {
            DecodedComponent::BehaviorStateMachine(machine) => Some(machine),
            _ => None,
        }
    }

    pub fn shared_visual_override(&self) -> Option<&EntityVisual> {
        match &self.decoded {
            DecodedComponent::SharedVisual(shared) => shared.visual.as_ref(),
            _ => None,
        }
    }

    pub fn shared_visual_source(&self) -> Option<&str> {
        match &self.decoded {
            DecodedComponent::SharedVisual(shared) => shared.source.as_deref(),
            _ => None,
        }
    }

    pub(crate) fn entity_references(&self) -> impl Iterator<Item = EntityReference<'_>> {
        let schema = self.descriptor();
        let ordinary = schema.into_iter().flat_map(move |schema| {
            schema.fields.iter().filter_map(move |field| {
                if field.kind != ComponentFieldKind::Entity {
                    return None;
                }
                Some(EntityReference {
                    field: field.id,
                    target: self.fields().get(field.id)?.as_str()?,
                    component: Some(schema.label),
                })
            })
        });
        let script = schema
            .filter(|schema| matches!(schema.id, LUAU_SCRIPT_ID | WASM_SCRIPT_ID))
            .into_iter()
            .flat_map(|_| self.fields())
            .filter_map(|(field, value)| {
                if value.get("type")?.as_str()? != "entity" || split_override_key(field).is_none() {
                    return None;
                }
                Some(EntityReference {
                    field,
                    target: value.get("value")?.as_str()?,
                    component: None,
                })
            });
        let behavior = self
            .behavior_state_machine()
            .into_iter()
            .flat_map(|machine| {
                machine
                    .trigger_references()
                    .map(|(target, _)| EntityReference {
                        field: "trigger",
                        target,
                        component: Some(BEHAVIOR_STATE_MACHINE_LABEL),
                    })
            });
        let binding = self
            .behavior_graph_binding()
            .into_iter()
            .flat_map(|binding| {
                binding
                    .sensors
                    .iter()
                    .map(|(slot, target)| EntityReference {
                        field: slot,
                        target,
                        component: Some(BEHAVIOR_STATE_MACHINE_LABEL),
                    })
            });
        ordinary.chain(script).chain(behavior).chain(binding)
    }

    pub fn remap_entity_references(
        &mut self,
        remap: impl Fn(&str) -> Option<String>,
    ) -> Result<()> {
        if let Some(record) = self.remapped(&remap)? {
            *self = record;
        }
        Ok(())
    }

    fn remapped(&self, remap: &impl Fn(&str) -> Option<String>) -> Result<Option<Self>> {
        if let Some(binding) = self.behavior_graph_binding() {
            let mut binding = binding.clone();
            let mut changed = false;
            for target in binding.sensors.values_mut() {
                if let Some(next) = remap(target).filter(|next| next != target) {
                    *target = next;
                    changed = true;
                }
            }
            if !changed {
                return Ok(None);
            }
            let mut authored = (*self.authored).clone();
            authored.fields = serde_json::from_value(serde_json::to_value(binding)?)?;
            return Self::new(authored).map(Some);
        }
        if let Some(machine) = self.behavior_state_machine() {
            let mut machine = machine.clone();
            if !machine.remap_triggers(remap) {
                return Ok(None);
            }
            let mut authored = (*self.authored).clone();
            authored.fields = serde_json::to_value(machine)?
                .as_object()
                .expect("behavior graph serializes to an object")
                .clone();
            return Self::new(authored).map(Some);
        }
        let mut authored = None;
        for reference in self.entity_references() {
            if let Some(target) =
                remap(reference.target).filter(|target| target != reference.target)
            {
                authored
                    .get_or_insert_with(|| (*self.authored).clone())
                    .fields
                    .insert(reference.field.to_owned(), reference.with_target(target)?);
            }
        }
        authored.map(Self::new).transpose()
    }
}

impl ComponentSet {
    pub fn shared_visual_override(&self) -> Option<&EntityVisual> {
        self.get(SHARED_VISUAL_ID)?.shared_visual_override()
    }

    pub fn shared_visual_source(&self) -> Option<&str> {
        self.get(SHARED_VISUAL_ID)?.shared_visual_source()
    }

    pub(crate) fn entity_references(&self) -> impl Iterator<Item = EntityReference<'_>> {
        self.0.iter().flat_map(ComponentRecord::entity_references)
    }

    pub fn remap_entity_references(
        &mut self,
        remap: impl Fn(&str) -> Option<String>,
    ) -> Result<()> {
        let mut replacements = Vec::new();
        for (index, record) in self.0.iter().enumerate() {
            if let Some(replacement) = record.remapped(&remap)? {
                replacements.push((index, replacement));
            }
        }
        for (index, replacement) in replacements {
            self.0[index] = replacement;
        }
        Ok(())
    }
}
