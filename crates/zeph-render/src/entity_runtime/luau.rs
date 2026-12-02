use std::sync::Arc;

use anyhow::Result;
use zeph_asset::{AssetId, RuntimeAssetDir};
use zeph_gameplay::script_properties::Field;
use zeph_scene::{EntityId, Runtime};

use crate::{
    components::LUAU_SCRIPT_ID, entity_scene::Entity, script_properties::ScriptProperties,
};

pub(super) struct Source {
    text: String,
    schema: ScriptProperties,
    fields: Option<Arc<[Field]>>,
}

impl Source {
    pub(super) fn load(directory: &RuntimeAssetDir, id: &AssetId) -> Result<Self> {
        let text = directory.load_script(id)?;
        let schema = ScriptProperties::parse(&text)?;
        let fields = schema.runtime_schema();
        Ok(Self {
            text,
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
    ) -> Result<()> {
        let record = authored
            .components
            .get(LUAU_SCRIPT_ID)
            .expect("Luau binding");
        let fields = self
            .schema
            .runtime_instance(self.fields.as_ref(), source, record)?;
        runtime.attach_luau_with_declared_properties(id, source.as_str(), &self.text, speed, fields)
    }
}
