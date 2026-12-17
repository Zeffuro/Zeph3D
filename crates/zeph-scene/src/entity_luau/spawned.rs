use std::sync::Arc;

use anyhow::{Result, ensure};
use zeph_ecs::World;
use zeph_gameplay::script_properties::Instance as DeclaredProperties;
use zeph_luau::{Script, SpawnedProgram};

use super::{Attachment, ENTITY_GRANTS, EntityLuau};
use crate::{
    EntityId, Runtime, entity_references::ReferenceBindings, native_properties::NativeGroups,
};

pub struct SpawnedLuauRecipe {
    program: SpawnedProgram,
    name: Arc<str>,
    speed: f32,
    fields: Option<DeclaredProperties>,
    needs_topology: bool,
}

impl SpawnedLuauRecipe {
    pub fn new(
        name: &str,
        source: Arc<str>,
        speed: f32,
        fields: Option<DeclaredProperties>,
    ) -> Result<Self> {
        ensure!(speed.is_finite(), "Luau speed must be finite");
        let mut recipe = Self {
            program: SpawnedProgram::compile(name, &source)?,
            name: Arc::from(name),
            speed,
            fields,
            needs_topology: false,
        };
        let mut script = recipe.instantiate()?;
        recipe.needs_topology = script.uses_entity_properties()
            || script.with_entity_references(|frame| !frame.target_ids().is_empty());
        Ok(recipe)
    }

    pub(crate) fn instantiate(&self) -> Result<Script> {
        Ok(Script::new_spawned(
            &self.program,
            ENTITY_GRANTS,
            self.fields.as_ref().map(DeclaredProperties::fresh),
        )?)
    }

    pub(crate) fn stage(
        &self,
        entity: EntityId,
        native: Option<(&NativeGroups, &World)>,
        resolve: impl FnMut(&str) -> Option<(EntityId, bool)>,
    ) -> Result<Attachment> {
        self.bind(entity, native, resolve, self.instantiate()?)
    }

    pub(crate) fn bind(
        &self,
        entity: EntityId,
        native: Option<(&NativeGroups, &World)>,
        mut resolve: impl FnMut(&str) -> Option<(EntityId, bool)>,
        mut script: Script,
    ) -> Result<Attachment> {
        let references = script.with_entity_references(|frame| {
            let references = ReferenceBindings::resolve(frame, native, &mut resolve)?;
            references.configure(frame);
            Ok::<_, anyhow::Error>(references)
        })?;
        let mut attachment =
            Attachment::new(entity, self.speed, script, Arc::clone(&self.name), true);
        attachment.references = references;
        Ok(attachment)
    }
}

impl Runtime {
    pub fn prepare_spawned_luau(&mut self, recipe: &SpawnedLuauRecipe) -> Result<()> {
        ensure!(
            !self.fixed_started,
            "Luau spawn recipes must be prepared before the first fixed update"
        );
        self.install_luau_system();
        crate::prefab_spawn::prepare_luau_workers();
        self.entity_luau.spawned_enabled = true;
        if recipe.needs_topology {
            self.property_topology.enable();
        }
        Ok(())
    }
}

impl EntityLuau {
    pub(crate) fn supports_spawned(&self) -> bool {
        self.spawned_enabled
    }

    pub(crate) fn install_spawned(
        &mut self,
        attachments: &mut Vec<Attachment>,
        attachment: Attachment,
    ) {
        debug_assert!(attachment.spawned);
        self.install(attachments, attachment);
    }

    pub(crate) fn remove_spawned(
        &mut self,
        attachments: &mut Vec<Attachment>,
        entity: EntityId,
    ) -> Option<Arc<super::ScriptFault>> {
        let index = attachments
            .iter()
            .position(|attachment| attachment.spawned && attachment.entity == entity)?;
        let attachment = attachments.remove(index);
        self.property_users -= usize::from(attachment.script.uses_entity_properties());
        self.faults.remove(&entity)
    }
}

#[cfg(test)]
mod tests;
