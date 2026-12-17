use std::sync::Arc;

use anyhow::{Context, Result};
use zeph_asset::AssetId;
use zeph_gameplay::script_properties::{Field, Instance};
use zeph_scene::{EntityId, EntityWasmModule, Runtime, SpawnedWasmRecipe};

use crate::{
    Project, components::WASM_SCRIPT_ID, entity_scene::Entity, script_properties::ScriptProperties,
    wasm_module_cache::ModuleCache,
};

use super::{ScriptSources, rust_script_properties, script_directory};

impl ScriptSources {
    pub(crate) fn with_wasm_candidate(
        project: &Project,
        id: &AssetId,
        bytes: &[u8],
    ) -> Result<Self> {
        id.plugin_relative_path()?;
        let source = Source::compile(&project.wasm_modules, id, bytes)
            .with_context(|| format!("Rust Script candidate {id}"))?;
        Ok(Self {
            candidate: Some((id.clone(), source)),
            ..Self::default()
        })
    }

    pub(crate) fn check_wasm_candidate(&self) -> Result<()> {
        if let Some((id, _)) = &self.candidate {
            anyhow::bail!("Rust Script {id} is not active in this scene or its spawnable prefabs");
        }
        Ok(())
    }

    pub(super) fn wasm(&mut self, project: &Project, id: &AssetId) -> Result<&Source> {
        if !self.wasm.contains_key(id) {
            let source = if let Some((_, source)) = self.candidate.take_if(|(asset, _)| asset == id)
            {
                source
            } else {
                let bytes = script_directory(project, &mut self.directory)?.load_wasm_plugin(id)?;
                Source::compile(&project.wasm_modules, id, &bytes)?
            };
            self.wasm.insert(id.clone(), source);
        }
        Ok(&self.wasm[id])
    }
}

pub(super) struct Source {
    id: Arc<str>,
    module: Arc<EntityWasmModule>,
    schema: ScriptProperties,
    fields: Option<Arc<[Field]>>,
}

impl Source {
    fn compile(cache: &ModuleCache, id: &AssetId, bytes: &[u8]) -> Result<Self> {
        let schema = rust_script_properties(bytes)?;
        let fields = schema.runtime_schema();
        Ok(Self {
            id: Arc::from(id.as_str()),
            schema,
            fields,
            module: cache.compile(bytes)?,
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
        runtime.attach_wasm_with_source(id, &self.module, fields, Arc::clone(&self.id))
    }

    pub(super) fn properties(&self, entity: &Entity, source: &AssetId) -> Result<Option<Instance>> {
        let record = entity.components.get(WASM_SCRIPT_ID).expect("Rust binding");
        self.schema
            .runtime_instance(self.fields.as_ref(), source, record)
    }

    pub(super) fn recipe(&self, fields: Option<Instance>) -> Result<SpawnedWasmRecipe> {
        Ok(SpawnedWasmRecipe::new(Arc::clone(&self.module), fields)?
            .with_source(Arc::clone(&self.id)))
    }
}
