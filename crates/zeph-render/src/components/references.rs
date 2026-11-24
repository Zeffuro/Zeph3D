use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use zeph_asset::AssetId;

use crate::{EntityVisual, entity_scene::validate_entity_id, prefab::MAX_NESTING_DEPTH};

use super::{
    AuthoredComponent, ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentRecord,
    ComponentSet, ComponentValue, DecodedComponent,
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
        let id = self.id;
        // Prefab templates can refer to a nested member before expansion yields a scene ID.
        for (index, part) in reference.split('/').enumerate() {
            ensure!(
                index < MAX_NESTING_DEPTH,
                "field {id:?} entity path exceeds {MAX_NESTING_DEPTH} segments"
            );
            validate_entity_id(part).map_err(|error| anyhow::anyhow!("field {id:?}: {error}"))?;
        }
        Ok(Some(reference))
    }
}

impl ComponentRecord {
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
        let Some(schema) = self.descriptor() else {
            return Ok(None);
        };
        let mut authored = None;
        for field in schema.fields {
            if field.kind != ComponentFieldKind::Entity {
                continue;
            }
            let Some(source) = self.fields().get(field.id).and_then(Value::as_str) else {
                continue;
            };
            if let Some(target) = remap(source).filter(|target| target != source) {
                authored
                    .get_or_insert_with(|| (*self.authored).clone())
                    .fields
                    .insert(field.id.to_owned(), Value::String(target));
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
