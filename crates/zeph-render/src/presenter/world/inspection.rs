use zeph_scene::EntityId;

use super::SceneRenderer;
use crate::components::{RuntimeComponentSnapshot, inspect_game_components};

impl SceneRenderer {
    fn placed_entity(&self, authored_id: &str) -> Option<EntityId> {
        self.authored_geometry
            .as_ref()?
            .entities()
            .find_map(|(entity, id)| (id == authored_id).then_some(entity))
    }

    pub fn runtime_local_translation(&self, authored_id: &str) -> Option<[f32; 3]> {
        let entity = self.placed_entity(authored_id)?;
        Some(self.runtime.as_ref()?.local_translation(entity)?.to_array())
    }

    pub fn entity_script_faults(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entity_script_fault_details()
            .map(|(name, fault, _)| (name, fault))
    }

    /// Display name, first Luau fault and source asset ID for each faulted attachment.
    pub fn entity_script_fault_details(&self) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
        #[cfg(feature = "luau")]
        {
            self.runtime.iter().flat_map(move |runtime| {
                runtime
                    .luau_fault_details()
                    .filter_map(move |(entity, fault, source)| {
                        let name = runtime
                            .spawned_script_name(entity)
                            .or_else(|| self.authored_geometry.as_ref()?.name(entity))?;
                        Some((name, fault, source))
                    })
            })
        }
        #[cfg(not(feature = "luau"))]
        std::iter::empty()
    }

    pub fn entity_script_fault(&self, _authored_id: &str) -> Option<&str> {
        #[cfg(feature = "luau")]
        {
            let runtime = self.runtime.as_ref()?;
            runtime.luau_fault(self.placed_entity(_authored_id)?)
        }
        #[cfg(not(feature = "luau"))]
        None
    }

    /// Luau faults retired during the most recent advance that ran fixed updates.
    pub fn retired_entity_script_fault_details(
        &self,
    ) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
        #[cfg(feature = "luau")]
        return self
            .runtime
            .iter()
            .flat_map(zeph_scene::Runtime::retired_luau_fault_details);
        #[cfg(not(feature = "luau"))]
        std::iter::empty()
    }

    pub fn entity_wasm_faults(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entity_wasm_fault_details()
            .map(|(name, fault, _)| (name, fault))
    }

    /// Display name, first Wasm fault and source asset ID for each faulted attachment.
    pub fn entity_wasm_fault_details(&self) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
        #[cfg(feature = "wasm")]
        {
            self.runtime.iter().flat_map(move |runtime| {
                runtime
                    .wasm_fault_details()
                    .filter_map(move |(entity, fault, source)| {
                        let name = runtime
                            .spawned_script_name(entity)
                            .or_else(|| self.authored_geometry.as_ref()?.name(entity))?;
                        Some((name, fault, source))
                    })
            })
        }
        #[cfg(not(feature = "wasm"))]
        std::iter::empty()
    }

    pub fn entity_wasm_fault(&self, authored_id: &str) -> Option<&str> {
        self.entity_wasm_faults()
            .find_map(|(id, fault)| (id == authored_id).then_some(fault))
    }

    /// Wasm faults retired during the most recent advance that ran fixed updates.
    pub fn retired_entity_wasm_fault_details(
        &self,
    ) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
        #[cfg(feature = "wasm")]
        return self
            .runtime
            .iter()
            .flat_map(zeph_scene::Runtime::retired_wasm_fault_details);
        #[cfg(not(feature = "wasm"))]
        std::iter::empty()
    }

    pub fn runtime_components(&self, authored_id: &str) -> Option<Vec<RuntimeComponentSnapshot>> {
        let runtime = self.runtime.as_ref()?;
        let entity = self.placed_entity(authored_id)?;
        Some(inspect_game_components(runtime, entity))
    }
}
