use zeph_gameplay::script_properties::Rule;

use super::{ScriptProperty, ScriptPropertyKind};

#[cfg(any(feature = "luau", feature = "wasm"))]
use {
    super::{AssetId, ComponentRecord, ComponentValue, ScriptProperties, ScriptValue},
    anyhow::Result,
    std::sync::Arc,
    zeph_gameplay::script_properties::{Field, Instance, Value},
};

impl ScriptProperty {
    pub fn runtime_writable(&self) -> bool {
        self.runtime_rule().writable()
    }

    fn runtime_rule(&self) -> Rule {
        match self.kind {
            ScriptPropertyKind::Number | ScriptPropertyKind::NumberSlider => {
                Rule::Number(self.range)
            }
            ScriptPropertyKind::Toggle => Rule::Bool,
            ScriptPropertyKind::Integer | ScriptPropertyKind::IntegerSlider => {
                Rule::Integer(self.integer_range)
            }
            ScriptPropertyKind::String => Rule::String,
            ScriptPropertyKind::Vector3 => Rule::Vector3,
            ScriptPropertyKind::Entity => Rule::Entity,
            ScriptPropertyKind::Asset => Rule::Asset,
            ScriptPropertyKind::Prefab => Rule::Prefab,
        }
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl ScriptProperties {
    pub(crate) fn runtime_schema(&self) -> Option<Arc<[Field]>> {
        (!self.fields().is_empty()).then(|| {
            self.fields()
                .iter()
                .map(|field| Field {
                    name: field.name.clone(),
                    rule: field.runtime_rule(),
                })
                .collect()
        })
    }

    pub(crate) fn runtime_instance(
        &self,
        schema: Option<&Arc<[Field]>>,
        source: &AssetId,
        record: &ComponentRecord,
    ) -> Result<Option<Instance>> {
        let Some(schema) = schema else {
            return Ok(None);
        };
        let values = self
            .fields()
            .iter()
            .map(|field| match field.value(source, record) {
                ComponentValue::Number(value) => Value::Number(value),
                ComponentValue::Bool(value) => Value::Bool(value),
                ComponentValue::Script(ScriptValue::Integer(value)) => Value::Integer(value),
                ComponentValue::Script(ScriptValue::String(value)) => Value::String(value),
                ComponentValue::Script(ScriptValue::Vector3(value)) => Value::Vector3(value),
                ComponentValue::Script(ScriptValue::Entity(value)) => Value::Entity(value),
                ComponentValue::Script(ScriptValue::Asset(value)) => {
                    Value::Asset(value.map(Into::into))
                }
                ComponentValue::Script(ScriptValue::Prefab(value)) => Value::Prefab(value),
                _ => unreachable!("checked script property type"),
            })
            .collect();
        Instance::new(Arc::clone(schema), values)
            .map(Some)
            .map_err(anyhow::Error::msg)
    }
}
