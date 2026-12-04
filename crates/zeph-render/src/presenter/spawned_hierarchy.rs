use zeph_gameplay::properties::EntityAnimationProperties;

use super::SceneRenderer;
#[cfg(any(feature = "luau", feature = "wasm"))]
use crate::animation_machine_runtime::AnimationMachines;
use crate::{AnimationMachineSnapshot, EntityId, SpawnedHierarchyNode};

pub struct SpawnedClipSnapshot<'a> {
    pub index: usize,
    pub name: Option<&'a str>,
    pub seconds: f32,
    pub progress: f32,
}

impl SceneRenderer {
    pub fn spawned_hierarchy_revision(&self) -> u64 {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        {
            self.runtime
                .as_ref()
                .map_or(0, zeph_scene::Runtime::spawned_hierarchy_revision)
        }
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        0
    }

    pub fn visit_spawned_hierarchy(&self, visit: impl FnMut(SpawnedHierarchyNode<'_>)) {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        if let Some(runtime) = &self.runtime {
            runtime.visit_spawned_hierarchy(visit);
        }
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        let _ = visit;
    }

    pub fn inspect_spawned_animation_with_inputs<R>(
        &self,
        entity: EntityId,
        inspect: impl FnOnce(AnimationMachineSnapshot<'_>, Option<&EntityAnimationProperties>) -> R,
    ) -> Option<R> {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        {
            self.runtime
                .as_ref()?
                .read_fixed_animation::<AnimationMachines, _>(|machines, properties| {
                    machines.inspect_spawned_with_inputs(entity, properties, inspect)
                })?
        }
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        {
            let _ = (entity, inspect);
            None
        }
    }

    pub fn inspect_spawned_direct_clip<R>(
        &self,
        entity: EntityId,
        inspect: impl FnOnce(SpawnedClipSnapshot<'_>) -> R,
    ) -> Option<R> {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        {
            let runtime = self.runtime.as_ref()?;
            let seconds = runtime.with_render_world(|world| world.sample_seconds());
            if let Some(clip) = self.entity_skins.spawned_direct_clip(entity, seconds) {
                return Some(inspect(clip));
            }
            runtime.read_fixed_gameplay::<AnimationMachines, _>(|machines| {
                machines.spawned_direct_clip(entity).map(inspect)
            })?
        }
        #[cfg(not(any(feature = "luau", feature = "wasm")))]
        {
            let _ = (entity, inspect);
            None
        }
    }
}
