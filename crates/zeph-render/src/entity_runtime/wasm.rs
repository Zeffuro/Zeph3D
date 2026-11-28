use anyhow::Result;
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_scene::{EntityId, EntityWasmModule, Runtime, WasmPropertyValue};

use crate::{
    components::{ComponentValue, WASM_SCRIPT_ID},
    entity_scene::Entity,
    script_properties::{ScriptProperties, ScriptValue},
};

use super::rust_script_properties;

pub(super) struct Source {
    module: EntityWasmModule,
    schema: ScriptProperties,
}

impl Source {
    pub(super) fn load(directory: &RuntimeAssetDir, id: &AssetId) -> Result<Self> {
        let bytes = directory.load_wasm_plugin(id)?;
        Ok(Self {
            schema: rust_script_properties(&bytes)?,
            module: EntityWasmModule::compile(&bytes)?,
        })
    }

    pub(super) fn attach(
        &self,
        runtime: &mut Runtime,
        id: EntityId,
        authored: &Entity,
        source: &AssetId,
    ) -> Result<()> {
        let record = authored
            .components
            .get(WASM_SCRIPT_ID)
            .expect("Rust binding");
        let fields = self.schema.fields();
        let values = (!fields.is_empty()).then(|| {
            fields
                .iter()
                .map(|field| {
                    let value = match field.value(source, record) {
                        ComponentValue::Number(value) => WasmPropertyValue::Number(value),
                        ComponentValue::Bool(value) => WasmPropertyValue::Bool(value),
                        ComponentValue::Script(ScriptValue::Integer(value)) => {
                            WasmPropertyValue::Integer(value)
                        }
                        ComponentValue::Script(ScriptValue::String(value)) => {
                            WasmPropertyValue::String(value)
                        }
                        ComponentValue::Script(ScriptValue::Vector3(value)) => {
                            WasmPropertyValue::Vector3(value)
                        }
                        ComponentValue::Script(ScriptValue::Entity(value)) => {
                            WasmPropertyValue::Entity(value)
                        }
                        ComponentValue::Script(ScriptValue::Asset(value)) => {
                            WasmPropertyValue::Asset(value)
                        }
                        _ => unreachable!("checked script property type"),
                    };
                    (field.name.clone(), value)
                })
                .collect()
        });
        runtime.attach_wasm_with_properties(id, &self.module, values)
    }
}
