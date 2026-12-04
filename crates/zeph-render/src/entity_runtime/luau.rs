use std::sync::Arc;

use anyhow::Result;
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_gameplay::script_properties::{Field, Instance};
use zeph_scene::{EntityId, Runtime, SpawnedLuauRecipe};

use crate::{
    components::LUAU_SCRIPT_ID, entity_scene::Entity, script_properties::ScriptProperties,
};

pub(super) struct Source {
    text: Arc<str>,
    schema: ScriptProperties,
    fields: Option<Arc<[Field]>>,
}

impl Source {
    pub(super) fn load(directory: &RuntimeAssetDir, id: &AssetId) -> Result<Self> {
        let text = directory.load_script(id)?;
        let schema = ScriptProperties::parse(&text)?;
        let fields = schema.runtime_schema();
        Ok(Self {
            text: Arc::from(text),
            schema,
            fields,
        })
    }

    pub(super) fn attach(
        &self,
        runtime: &mut Runtime,
        id: EntityId,
        authored: &Entity,
        source: &AssetId,
        speed: f32,
        spawns: &mut super::spawn_prefabs::Grants,
    ) -> Result<()> {
        let fields = self.properties(authored, source)?;
        spawns.record(id, fields.as_ref());
        runtime.attach_luau_with_declared_properties(id, source.as_str(), &self.text, speed, fields)
    }

    pub(super) fn properties(&self, entity: &Entity, source: &AssetId) -> Result<Option<Instance>> {
        let record = entity.components.get(LUAU_SCRIPT_ID).expect("Luau binding");
        self.schema
            .runtime_instance(self.fields.as_ref(), source, record)
    }

    pub(super) fn recipe(
        &self,
        source: &AssetId,
        speed: f32,
        fields: Option<Instance>,
    ) -> Result<SpawnedLuauRecipe> {
        SpawnedLuauRecipe::new(source.as_str(), Arc::clone(&self.text), speed, fields)
    }
}
