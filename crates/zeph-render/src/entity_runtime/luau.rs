use anyhow::Result;
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_scene::{EntityId, LuauPropertyValue, Runtime};

use crate::{
    components::{ComponentValue, LUAU_SCRIPT_ID},
    entity_scene::Entity,
    script_properties::{ScriptProperties, ScriptValue},
};

pub(super) struct Source {
    text: String,
    schema: ScriptProperties,
}

impl Source {
    pub(super) fn load(directory: &RuntimeAssetDir, id: &AssetId) -> Result<Self> {
        let text = directory.load_script(id)?;
        let schema = ScriptProperties::parse(&text)?;
        Ok(Self { text, schema })
    }

    pub(super) fn attach(
        &self,
        runtime: &mut Runtime,
        id: EntityId,
        authored: &Entity,
        source: &AssetId,
        speed: f32,
    ) -> Result<()> {
        let record = authored
            .components
            .get(LUAU_SCRIPT_ID)
            .expect("Luau binding");
        let fields = self.schema.fields();
        let values = (!fields.is_empty()).then(|| {
            fields
                .iter()
                .map(|field| {
                    let value = match field.value(source, record) {
                        ComponentValue::Number(number) => LuauPropertyValue::Number(number),
                        ComponentValue::Bool(boolean) => LuauPropertyValue::Bool(boolean),
                        ComponentValue::Script(ScriptValue::Integer(value)) => {
                            LuauPropertyValue::Integer(value)
                        }
                        ComponentValue::Script(ScriptValue::String(value)) => {
                            LuauPropertyValue::String(value)
                        }
                        ComponentValue::Script(ScriptValue::Vector3(value)) => {
                            LuauPropertyValue::Vector3(value)
                        }
                        ComponentValue::Script(ScriptValue::Entity(value)) => {
                            LuauPropertyValue::Entity(value)
                        }
                        ComponentValue::Script(ScriptValue::Asset(value)) => {
                            LuauPropertyValue::Asset(value.map(Into::into))
                        }
                        _ => unreachable!("checked script property type"),
                    };
                    (field.name.clone(), value)
                })
                .collect::<Vec<_>>()
        });
        runtime.attach_luau_with_properties(
            id,
            source.as_str(),
            &self.text,
            speed,
            values.as_deref(),
        )
    }
}
