use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use zeph_gameplay::properties::MAX_WORLD_COMPONENT;

use super::{EditCommand, EntityPropertyEdit, EntityTransformField, TRANSFORM_COMPONENT_ID};
use crate::EntityTransform;

pub struct MarkerSize;

impl MarkerSize {
    pub const ID: &str = "showcase-tools/marker-size";
    pub const LABEL: &str = "Marker size";
    pub const ENTITY_PREFIX: &str = "showcase-marker";
    pub const HELP: &str =
        "Set all three local scale axes to one multiplier. The value must be finite and nonzero.";

    pub fn applies_to(entity: &str) -> bool {
        entity
            .strip_prefix(Self::ENTITY_PREFIX)
            .and_then(|suffix| suffix.strip_prefix('-'))
            .is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|digit| digit.is_ascii_digit())
            })
    }

    pub fn command(scene: &str, entity: &str, value: f32) -> Result<EditCommand> {
        Self::validate_target(entity)?;
        Self::validate_value(value).map_err(anyhow::Error::msg)?;
        Ok(EditCommand::SetEntityProperty {
            scene: scene.to_owned(),
            entities: vec![entity.to_owned()],
            property: EntityPropertyEdit::TransformFields {
                fields: BTreeMap::from([(EntityTransformField::Scale, Some([value; 3]))]),
            },
        })
    }

    pub fn validate_value(value: f32) -> Result<(), &'static str> {
        if value.is_finite() && value != 0.0 {
            Ok(())
        } else {
            Err("Enter a finite, nonzero scale multiplier.")
        }
    }

    pub(super) fn schema() -> Value {
        json!({
            "id": Self::ID, "label": Self::LABEL, "description": Self::HELP,
            "kind": {"type": "number", "units": "multiplier", "finite": true, "nonzero": true,
                     "world_component_limit": MAX_WORLD_COMPONENT},
            "default": EntityTransform::default().scale[0],
            "applicable_to": {"entity_id_pattern": format!("^{}-[0-9]+$", Self::ENTITY_PREFIX)},
            "alias_for": {"component": TRANSFORM_COMPONENT_ID, "field": EntityTransformField::Scale.id()},
            "runtime": {"read": false, "write": false},
        })
    }

    pub(super) fn snapshot(scale: [f32; 3], canonical: &Value) -> Value {
        let [x, y, z] = scale;
        let uniform = x == y && x == z;
        json!({
            "schema": Self::schema(), "value": uniform.then_some(x), "mixed": !uniform,
            "origin": canonical["origin"], "axis_origins": canonical["axis_origins"],
        })
    }

    pub(super) fn transform_fields(
        mut fields: BTreeMap<String, Value>,
        entities: &[String],
    ) -> Result<BTreeMap<EntityTransformField, Option<[f32; 3]>>> {
        let size = fields.remove(Self::ID);
        let mut fields: BTreeMap<_, _> =
            serde_json::from_value(Value::Object(fields.into_iter().collect()))?;
        if let Some(size) = size {
            for entity in entities {
                Self::validate_target(entity)?;
            }
            let size: Option<f32> = serde_json::from_value(size)?;
            ensure!(
                fields
                    .insert(EntityTransformField::Scale, size.map(|size| [size; 3]))
                    .is_none(),
                "use {} or scale in the same transform edit",
                Self::ID
            );
            if let Some(size) = size {
                Self::validate_value(size).map_err(anyhow::Error::msg)?;
            }
        }
        Ok(fields)
    }

    fn validate_target(entity: &str) -> Result<()> {
        ensure!(
            Self::applies_to(entity),
            "{entity:?} is not a showcase marker"
        );
        Ok(())
    }
}
