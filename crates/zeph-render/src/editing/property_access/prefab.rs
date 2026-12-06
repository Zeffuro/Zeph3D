use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{PrefabProperty, PropertyOrigin};

use super::super::EntityAxis;
use super::{
    EntityPropertyEdit, EntityTransformField, TRANSFORM_COMPONENT_ID, ordinary::OrdinaryProperties,
};

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Revert {
    Whole(bool),
    Axes(
        #[serde(deserialize_with = "crate::recipe::deserialize_unique_map")]
        BTreeMap<EntityTransformField, Vec<EntityAxis>>,
    ),
}

impl Revert {
    pub(super) fn edit(self, component: &str) -> Result<EntityPropertyEdit> {
        let properties = match self {
            Self::Whole(value) => {
                ensure!(
                    value && component != TRANSFORM_COMPONENT_ID,
                    "use true for a name, visual or component revert"
                );
                let property = match OrdinaryProperties::for_component(component) {
                    Some(properties) => properties.prefab_property(),
                    None => {
                        crate::components::validate_id(component)?;
                        PrefabProperty::Component {
                            component: component.to_owned(),
                        }
                    }
                };
                vec![property]
            }
            Self::Axes(axes) => {
                ensure!(
                    component == TRANSFORM_COMPONENT_ID,
                    "list axes on the transform component"
                );
                ensure!(
                    !axes.is_empty() && axes.values().all(|axes| !axes.is_empty()),
                    "choose one or more transform axes to revert"
                );
                axes.into_iter()
                    .flat_map(|(property, axes)| {
                        axes.into_iter()
                            .map(move |axis| PrefabProperty::TransformAxis { property, axis })
                    })
                    .collect()
            }
        };
        Ok(EntityPropertyEdit::RevertPrefab { properties })
    }
}

pub(super) fn annotate(mut snapshot: Value, origin: PropertyOrigin) -> Value {
    snapshot["origin"] = json!(origin);
    if let Some(fields) = snapshot.get_mut("fields").and_then(Value::as_object_mut) {
        for field in fields.values_mut() {
            field["origin"] = json!(origin);
        }
    }
    snapshot
}
