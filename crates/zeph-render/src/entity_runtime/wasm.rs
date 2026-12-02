use std::sync::Arc;

use anyhow::Result;
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_gameplay::script_properties::Field;
use zeph_scene::{EntityId, EntityWasmModule, Runtime};

use crate::{
    components::WASM_SCRIPT_ID, entity_scene::Entity, script_properties::ScriptProperties,
};

use super::rust_script_properties;

pub(super) struct Source {
    module: EntityWasmModule,
    schema: ScriptProperties,
    fields: Option<Arc<[Field]>>,
}

impl Source {
    pub(super) fn load(directory: &RuntimeAssetDir, id: &AssetId) -> Result<Self> {
        let bytes = directory.load_wasm_plugin(id)?;
        let schema = rust_script_properties(&bytes)?;
        let fields = schema.runtime_schema();
        Ok(Self {
            schema,
            fields,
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
        let fields = self
            .schema
            .runtime_instance(self.fields.as_ref(), source, record)?;
        runtime.attach_wasm_with_declared_properties(id, &self.module, fields)
    }
}
