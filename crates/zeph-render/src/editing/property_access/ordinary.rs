use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use zeph_gameplay::properties::MAX_WORLD_COMPONENT;

use super::super::{EntityPropertyEdit, EntityVisualFields};
use crate::{
    Entity, EntityVisual, PrefabProperty, SpriteFacing, entity_scene::MAX_ENTITY_NAME_CHARS,
};

pub(super) enum OrdinaryProperties {
    Entity,
    Visual,
}

impl OrdinaryProperties {
    pub(super) const ALL: [Self; 2] = [Self::Entity, Self::Visual];

    pub(super) fn id(&self) -> &'static str {
        match self {
            Self::Entity => "zeph/entity",
            Self::Visual => "zeph/visual",
        }
    }

    pub(super) fn for_component(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|properties| properties.id() == id)
    }

    pub(super) fn schema(self) -> Value {
        let (label, fields) = match self {
            Self::Entity => ("Entity", vec![name_field()]),
            Self::Visual => ("Visual", visual_fields().to_vec()),
        };
        json!({"id": self.id(), "version": 1, "label": label, "presence": "always", "fields": fields,
               "prefab_revert": if matches!(self, Self::Entity) { "name" } else { "visual" }})
    }

    pub(super) fn prefab_property(&self) -> PrefabProperty {
        match self {
            Self::Entity => PrefabProperty::Name,
            Self::Visual => PrefabProperty::Visual,
        }
    }

    pub(super) fn snapshot(&self, entity: &Entity) -> Value {
        let fields = match self {
            Self::Entity => BTreeMap::from([("name", value(name_field(), json!(entity.name)))]),
            Self::Visual => visual_snapshot(entity.visual.as_ref()),
        };
        json!({"version": 1, "schema_available": true, "fields": fields})
    }

    pub(super) fn edit(self, mut fields: BTreeMap<String, Value>) -> Result<EntityPropertyEdit> {
        if matches!(self, Self::Entity) {
            let name = fields.remove("name").context("expected an entity name")?;
            ensure!(fields.is_empty(), "name is the editable entity field");
            return Ok(EntityPropertyEdit::Name {
                value: serde_json::from_value(name)?,
            });
        }
        if let Some(definition) = fields.remove("definition") {
            ensure!(
                fields.is_empty(),
                "use the visual definition or individual fields in the same row"
            );
            return Ok(EntityPropertyEdit::Visual {
                value: serde_json::from_value(definition)?,
            });
        }
        Ok(EntityPropertyEdit::VisualFields {
            fields: serde_json::from_value::<EntityVisualFields>(Value::Object(
                fields.into_iter().collect(),
            ))?,
        })
    }
}

fn name_field() -> Value {
    json!({
        "id": "name", "label": "Name",
        "kind": {"type": "string", "max_length": MAX_ENTITY_NAME_CHARS},
        "runtime": {"read": false, "write": false},
    })
}

fn visual_fields() -> [Value; 5] {
    let field = |id, label, kind| json!({"id": id, "label": label, "kind": kind, "runtime": {"read": false, "write": false}});
    [
        field(
            "definition",
            "Visual",
            json!({
                "type": "object", "value_type": "entity_visual", "nullable": true,
            }),
        ),
        field(
            "asset",
            "Asset",
            json!({
                "type": "asset", "namespaces": {"sprite": "texture", "mesh": "mesh"},
                "applicable_to": ["sprite", "mesh"],
            }),
        ),
        field(
            "size",
            "Size",
            json!({
                "type": "vector2", "exclusive_min": 0.0, "max": MAX_WORLD_COMPONENT,
                "units": "scene_units", "applicable_to": ["sprite"],
            }),
        ),
        field(
            "facing",
            "Facing",
            json!({
                "type": "enum", "values": ["fixed", "face_camera", "face_camera_upright"],
                "applicable_to": ["sprite"], "default": SpriteFacing::default(),
            }),
        ),
        field(
            "material",
            "Material",
            json!({
                "type": "material", "nullable": true, "applicable_to": ["mesh"],
            }),
        ),
    ]
}

fn visual_snapshot(visual: Option<&EntityVisual>) -> BTreeMap<&'static str, Value> {
    let [definition, asset, size, facing, material] = visual_fields();
    let mut fields = BTreeMap::from([("definition", value(definition, json!(visual)))]);
    match visual {
        Some(EntityVisual::Sprite {
            texture,
            size: extent,
            facing: mode,
        }) => {
            fields.insert("asset", value(asset, json!(texture)));
            fields.insert("size", value(size, json!(extent)));
            fields.insert("facing", value(facing, json!(mode)));
        }
        Some(EntityVisual::Mesh {
            asset: mesh,
            material: surface,
        }) => {
            fields.insert("asset", value(asset, json!(mesh)));
            fields.insert("material", value(material, json!(surface)));
        }
        _ => {}
    }
    fields
}

fn value(schema: Value, value: Value) -> Value {
    json!({"schema": schema, "value": value})
}
