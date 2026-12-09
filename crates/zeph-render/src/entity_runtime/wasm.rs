use std::sync::Arc;

use anyhow::Result;
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_gameplay::script_properties::{Field, Instance};
use zeph_scene::{EntityId, EntityWasmModule, Runtime, SpawnedWasmRecipe};

use crate::{
    components::WASM_SCRIPT_ID, entity_scene::Entity, script_properties::ScriptProperties,
    wasm_module_cache::ModuleCache,
};

use super::rust_script_properties;

pub(super) struct Source {
    module: Arc<EntityWasmModule>,
    schema: ScriptProperties,
    fields: Option<Arc<[Field]>>,
}

impl Source {
    pub(super) fn load(
        cache: &ModuleCache,
        directory: &RuntimeAssetDir,
        id: &AssetId,
    ) -> Result<Self> {
        let bytes = directory.load_wasm_plugin(id)?;
        let schema = rust_script_properties(&bytes)?;
        let fields = schema.runtime_schema();
        Ok(Self {
            schema,
            fields,
            module: cache.compile(&bytes)?,
        })
    }

    pub(super) fn attach(
        &self,
        runtime: &mut Runtime,
        id: EntityId,
        authored: &Entity,
        source: &AssetId,
        spawns: &mut super::spawn_prefabs::Grants,
    ) -> Result<()> {
        let fields = self.properties(authored, source)?;
        spawns.record(id, fields.as_ref());
        runtime.attach_wasm_with_declared_properties(id, &self.module, fields)
    }

    pub(super) fn properties(&self, entity: &Entity, source: &AssetId) -> Result<Option<Instance>> {
        let record = entity.components.get(WASM_SCRIPT_ID).expect("Rust binding");
        self.schema
            .runtime_instance(self.fields.as_ref(), source, record)
    }

    pub(super) fn recipe(&self, fields: Option<Instance>) -> Result<SpawnedWasmRecipe> {
        SpawnedWasmRecipe::new(Arc::clone(&self.module), fields)
    }
}
