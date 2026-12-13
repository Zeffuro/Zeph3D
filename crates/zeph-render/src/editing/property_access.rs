use std::collections::{BTreeMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_gameplay::{properties::PropertyKey, script_properties};

use super::{EditCommand, EditSession, EntityPropertyEdit, EntityTransformField, PropertyUnits};
use crate::{
    Entity, EntityTransform, PrefabProperty, PrefabPropertyLayer, Project,
    components::{self, ComponentField, ComponentFieldEdits, ComponentRecord, ComponentValue},
    script_properties::{OVERRIDE_PREFIX, ScriptProperties, override_key, split_override_key},
};

mod animation;
mod marker_size;
mod ordinary;
mod prefab;
mod structured;
pub use animation::{animation_input_field, animation_state_field};
pub use marker_size::MarkerSize;
use ordinary::OrdinaryProperties;
use structured::Definition;

pub const TRANSFORM_COMPONENT_ID: &str = "zeph/transform";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyTarget {
    pub scene: String,
    pub entity: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyPatch {
    pub revision: u64,
    edits: Vec<PropertyEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PropertyEdit {
    scene: String,
    entities: Vec<String>,
    component: String,
    present: Option<bool>,
    #[serde(default, deserialize_with = "crate::recipe::deserialize_unique_map")]
    fields: BTreeMap<String, Value>,
    revert: Option<prefab::Revert>,
}

#[derive(Serialize)]
pub struct PropertyPatchOutcome {
    pub revision: u64,
    pub changed: bool,
}

pub fn property_schema() -> Value {
    let mut transform_fields: Vec<_> = EntityTransformField::ALL.map(transform_field).into();
    transform_fields.push(MarkerSize::schema());
    let mut types = vec![json!({
        "id": TRANSFORM_COMPONENT_ID,
        "version": 1,
        "label": "Transform",
        "presence": "always",
        "prefab_revert": "axes",
        "fields": transform_fields,
    })];
    types.extend(OrdinaryProperties::ALL.map(OrdinaryProperties::schema));
    types.extend(components::descriptors().iter().map(|schema| {
        let definition = Definition::for_component(schema.id);
        let mut fields: Vec<Value> = schema
            .fields
            .iter()
            .map(|field| registered_field(schema.id, field))
            .collect();
        fields.extend(definition.map(Definition::schema));
        let mut entry = json!({
            "id": schema.id, "label": schema.label, "version": schema.version,
            "fields": fields,
            "prefab_revert": "component",
            "presence": if definition.is_some_and(Definition::requires_definition) {
                "requires_definition"
            } else {
                "editable"
            },
        });
        describe_registered_references(&mut entry, schema.id);
        if schema.id == components::ANIMATION_STATE_MACHINE_ID {
            animation::describe_type(&mut entry);
        }
        entry
    }));
    json!({ "types": types })
}

impl EditSession {
    pub fn inspect_entity_properties(&self, scene: &str, entity: &str) -> Result<Value> {
        let (_, definition) = super::prefabs::authored(self.project(), scene)?;
        let row = definition
            .entities
            .iter()
            .find(|row| row.id == entity)
            .with_context(|| format!("unknown entity {entity:?}"))?;
        let mut components = BTreeMap::new();
        let layer = definition.prefab_property_layer(entity);
        components.insert(TRANSFORM_COMPONENT_ID, transform_snapshot(row, layer));
        for properties in OrdinaryProperties::ALL {
            let origin = layer.origin(&properties.prefab_property());
            components.insert(
                properties.id(),
                prefab::annotate(properties.snapshot(row), origin),
            );
        }
        for record in row.components.iter() {
            components.entry(record.id()).or_insert_with(|| {
                prefab::annotate(
                    component_snapshot(self.project(), row, record),
                    layer.origin(&PrefabProperty::Component {
                        component: record.id().to_owned(),
                    }),
                )
            });
        }
        for component in layer.removed_components() {
            components.entry(component).or_insert_with(|| {
                json!({
                    "present": false, "origin": "override",
                })
            });
        }
        Ok(json!({
            "revision": self.revision(),
            "editing": self.has_active_transaction(),
            "scene": scene,
            "entity": entity,
            "components": components,
        }))
    }

    pub fn apply_property_patch(&mut self, patch: PropertyPatch) -> Result<PropertyPatchOutcome> {
        ensure!(self.transaction.is_none(), "an edit transaction is active");
        ensure!(
            self.revision() == patch.revision,
            "property revision {} is stale; current revision is {}",
            patch.revision,
            self.revision()
        );
        ensure!(!patch.edits.is_empty(), "choose one or more property edits");
        let mut targets = HashSet::new();
        for edit in &patch.edits {
            ensure!(!edit.entities.is_empty(), "choose one or more entities");
            ensure!(
                !edit.fields.is_empty() || edit.present.is_some() || edit.revert.is_some(),
                "choose one or more fields, set component presence, or revert a prefab property"
            );
            for entity in &edit.entities {
                ensure!(
                    targets.insert((&edit.scene, entity, &edit.component)),
                    "duplicate property target {entity:?} component {:?} in scene {:?}; combine its fields",
                    edit.component,
                    edit.scene
                );
            }
        }
        let mut commands = Vec::new();
        for (index, edit) in patch.edits.into_iter().enumerate() {
            commands.extend(
                edit.command(self.project())
                    .with_context(|| format!("property edit {}", index + 1))?,
            );
        }
        self.begin_transaction()?;
        if let Err(error) = self.preview_transaction(commands) {
            self.cancel_transaction()?;
            return Err(error);
        }
        let changed = self.commit_transaction()?;
        Ok(PropertyPatchOutcome {
            revision: self.revision(),
            changed,
        })
    }
}

impl PropertyEdit {
    fn command(self, project: &Project) -> Result<Vec<EditCommand>> {
        let Self {
            scene,
            entities,
            component,
            present,
            mut fields,
            revert,
        } = self;
        ensure!(
            present != Some(false) || fields.is_empty(),
            "a removed component cannot also have field edits"
        );
        let make_command = |property| EditCommand::SetEntityProperty {
            scene: scene.clone(),
            entities: entities.clone(),
            property,
        };
        if let Some(revert) = revert {
            ensure!(
                present.is_none() && fields.is_empty(),
                "a prefab revert cannot also set fields or component presence"
            );
            return Ok(vec![make_command(revert.edit(&component)?)]);
        }
        if let Some(properties) = OrdinaryProperties::for_component(&component) {
            ensure!(
                present.is_none(),
                "edit fields on the entity or visual instead of component presence"
            );
            return Ok(vec![make_command(properties.edit(fields)?)]);
        }
        let mut commands = Vec::new();
        let structured = Definition::for_component(&component);
        if component == TRANSFORM_COMPONENT_ID {
            ensure!(present.is_none(), "an entity's transform is always present");
        } else if let Some(present) = present
            && (fields.is_empty()
                || structured.is_none_or(|value| {
                    matches!(value, Definition::BoxTrigger | Definition::BoneTrigger)
                }))
        {
            commands.push(make_command(EntityPropertyEdit::ComponentPresence {
                component: component.clone(),
                present,
            }));
        }
        if fields.is_empty() {
            return Ok(commands);
        }
        let property = if component == TRANSFORM_COMPONENT_ID {
            EntityPropertyEdit::TransformFields {
                fields: MarkerSize::transform_fields(fields, &entities)?,
            }
        } else if let Some(structured) = structured {
            let (_, definition) = super::prefabs::authored(project, &scene)?;
            for id in &entities {
                let entity = definition
                    .entities
                    .iter()
                    .find(|row| row.id == *id)
                    .with_context(|| format!("unknown entity {id:?}"))?;
                structured::validate_target(
                    entity.components.get(&component),
                    present == Some(true),
                )?;
            }
            ensure!(
                fields.len() == 1,
                "edit the component's single definition field"
            );
            let value = fields
                .remove(structured::FIELD)
                .context("expected a definition field")?;
            structured.edit(value, present == Some(true))?
        } else {
            let fields: ComponentFieldEdits =
                serde_json::from_value(Value::Object(fields.into_iter().collect()))?;
            if matches!(
                component.as_str(),
                components::LUAU_SCRIPT_ID | components::WASM_SCRIPT_ID
            ) && fields.keys().any(|id| id.starts_with(OVERRIDE_PREFIX))
            {
                let (_, definition) = super::prefabs::authored(project, &scene)?;
                for id in &entities {
                    let entity = definition
                        .entities
                        .iter()
                        .find(|row| row.id == *id)
                        .with_context(|| format!("unknown entity {id:?}"))?;
                    validate_script_edits(
                        project,
                        entity,
                        &component,
                        &fields,
                        present == Some(true),
                    )
                    .with_context(|| format!("{id:?} {component:?}"))?;
                }
            }
            EntityPropertyEdit::ComponentFields { component, fields }
        };
        commands.push(make_command(property));
        Ok(commands)
    }
}

fn transform_field(field: EntityTransformField) -> Value {
    let metadata = field.metadata();
    let units = match metadata.units {
        PropertyUnits::SceneUnits => "scene_units",
        PropertyUnits::Degrees => "degrees",
        PropertyUnits::Multiplier => "multiplier",
    };
    json!({
        "id": field.id(),
        "label": metadata.label,
        "kind": {"type": "vector3", "units": units},
        "default": field.values(&EntityTransform::default()),
        "runtime": runtime_access(TRANSFORM_COMPONENT_ID, field.id()),
    })
}

fn registered_field(component: &str, field: &ComponentField) -> Value {
    json!({
        "id": field.id,
        "label": field.label,
        "kind": field.kind,
        "default": field.default,
        "description": components::field_description(component, field.id),
        "runtime": runtime_access(component, field.id),
    })
}

fn describe_registered_references(snapshot: &mut Value, component: &str) {
    let fields = components::script_fields(component);
    if !fields.is_empty() {
        snapshot["referenced_fields"] = Value::Array(
            fields
                .into_iter()
                .map(|(field, info)| {
                    json!({
                        "id": field.id, "label": field.label, "kind": field.kind,
                        "description": components::field_description(component, field.id),
                        "read": true, "write": info.writable
                    })
                })
                .collect(),
        );
    }
}

fn runtime_access(component: &str, field: &str) -> Value {
    let supported = PropertyKey::resolve(component, field).is_some();
    json!({"read": supported, "write": supported})
}

fn transform_snapshot(entity: &Entity, layer: PrefabPropertyLayer<'_>) -> Value {
    let transform = &entity.transform;
    let fields = EntityTransformField::ALL.map(|field| {
        let [x, y, z] = super::EntityAxis::ALL.map(|axis| {
            layer.origin(&PrefabProperty::TransformAxis {
                property: field,
                axis,
            })
        });
        let origin = if x == y && y == z {
            json!(x)
        } else {
            json!("mixed")
        };
        (
            field.id(),
            json!({"schema": transform_field(field), "value": field.values(transform),
                   "origin": origin, "axis_origins": {"x": x, "y": y, "z": z}}),
        )
    });
    let mut fields = BTreeMap::from(fields);
    if MarkerSize::applies_to(&entity.id) {
        let scale = &fields[EntityTransformField::Scale.id()];
        fields.insert(MarkerSize::ID, MarkerSize::snapshot(transform.scale, scale));
    }
    json!({"version": 1, "schema_available": true, "fields": fields})
}

fn component_snapshot(project: &Project, entity: &Entity, record: &ComponentRecord) -> Value {
    let Some(schema) = record.descriptor() else {
        return json!({
            "version": record.version(),
            "required": record.required(),
            "schema_available": false,
            "stored_fields": record.fields(),
        });
    };
    let mut fields: BTreeMap<_, _> = schema
        .fields
        .iter()
        .map(|field| {
            (
                field.id.to_owned(),
                json!({
                    "schema": registered_field(record.id(), field), "value": record.field(field),
                    "authored": record.has_authored_field(field.id),
                }),
            )
        })
        .collect();
    let definition = Definition::for_component(record.id());
    if let Some(definition) = definition {
        fields.insert(
            structured::FIELD.into(),
            json!({
                "schema": definition.schema(),
                "value": record.fields(),
            }),
        );
    }
    let mut stored_fields: BTreeMap<_, _> = record
        .fields()
        .iter()
        .filter(|(id, _)| definition.is_none() && !fields.contains_key(*id))
        .collect();
    let mut schema_error = None;
    if let Some(source) = script_source(entity, record.id()) {
        match script_properties(project, source) {
            Ok(properties) => {
                for field in properties.fields() {
                    let id = override_key(source, &field.name);
                    let mut schema = json!(field);
                    schema["id"] = json!(id);
                    schema["runtime"] = json!({
                        "read": true,
                        "write": field.runtime_writable(),
                        "component": script_properties::COMPONENT_ID,
                        "field": field.name,
                    });
                    let raw = record.fields().get(&id);
                    let value = raw.and_then(|raw| field.decode_override(raw));
                    let mut entry = json!({
                        "schema": schema, "value": value.as_ref().unwrap_or(&field.default),
                        "authored": raw.is_some(),
                    });
                    if value.is_some() {
                        stored_fields.remove(&id);
                    } else if raw.is_some() {
                        entry["stale"] = json!(true);
                    }
                    fields.insert(id, entry);
                }
            }
            Err(error) => schema_error = Some(format!("{error:#}")),
        }
    }
    let mut snapshot = json!({
        "version": record.version(),
        "required": record.required(),
        "schema_available": true,
        "fields": fields,
        "stored_fields": stored_fields,
        "script_schema_error": schema_error,
    });
    match record.id() {
        components::LUAU_SCRIPT_ID => {
            snapshot["attachment_enabled"] = json!(entity.components.active_luau().is_some());
        }
        components::WASM_SCRIPT_ID => {
            snapshot["attachment_enabled"] = json!(entity.components.active_wasm().is_some());
        }
        components::ANIMATION_STATE_MACHINE_ID => {
            animation::describe_entity(&mut snapshot, project, entity);
        }
        _ => describe_registered_references(&mut snapshot, record.id()),
    }
    snapshot
}

fn script_source<'a>(entity: &'a Entity, component: &str) -> Option<&'a AssetId> {
    match component {
        components::LUAU_SCRIPT_ID => entity.components.luau_source(),
        components::WASM_SCRIPT_ID => entity.components.wasm_source(),
        _ => None,
    }
}

fn script_properties(project: &Project, source: &AssetId) -> Result<ScriptProperties> {
    let root = project
        .cooked_asset_root
        .as_deref()
        .context("project asset directory is unavailable")?;
    let directory = RuntimeAssetDir::open(root)?;
    if source.as_str().starts_with("script/") {
        ScriptProperties::parse(&directory.load_script(source)?)
    } else {
        crate::rust_script_properties(&directory.load_wasm_plugin(source)?)
    }
    .with_context(|| format!("read declared properties for {source}"))
}

fn validate_script_edits(
    project: &Project,
    entity: &Entity,
    component: &str,
    fields: &ComponentFieldEdits,
    attaching: bool,
) -> Result<()> {
    let record = entity.components.get(component);
    ensure!(record.is_some() || attaching, "component is absent");
    let mut edits = fields
        .iter()
        .filter(|(id, value)| {
            id.starts_with(OVERRIDE_PREFIX)
                && (value.is_some() || !record.is_some_and(|record| record.has_authored_field(id)))
        })
        .peekable();
    if edits.peek().is_none() {
        return Ok(());
    }
    let source = match fields.get("source") {
        Some(Some(ComponentValue::Reference(source))) => Some(AssetId::parse(source.clone())?),
        Some(None) => None,
        Some(Some(_)) => anyhow::bail!("script source must be a script asset ID"),
        None => script_source(entity, component).cloned(),
    }
    .context("assign a script before editing its declared properties")?;
    let properties = script_properties(project, &source)?;
    for (id, value) in edits {
        let (_, name) = split_override_key(id)
            .filter(|(scope, _)| *scope == source.as_str())
            .with_context(|| format!("property {id:?} does not belong to {source}"))?;
        let field = properties
            .fields()
            .iter()
            .find(|field| field.name == name)
            .with_context(|| format!("{source} does not declare property {name:?}"))?;
        ensure!(
            value.as_ref().is_none_or(|value| field.accepts(value)),
            "value for {id:?} does not match the declared type or bounds"
        );
    }
    Ok(())
}
