use std::{collections::HashSet, sync::Arc};

use anyhow::{Context, Result, ensure};
use zeph_ecs::World;
use zeph_gameplay::{
    OutlineStyle,
    properties::{EntityProperties, ReferenceFrame},
};
use zeph_schedule::ComponentAccess;

use crate::{
    AnimationProperties, EntityId, LocalTransform, Pose, Runtime,
    native_properties::{NativeGroup, NativeGroups},
    raycasts::RuntimePropertyWrites,
    script_properties::TransformHierarchy,
    script_state::{ScriptOutlines, ScriptState},
};

#[derive(Default)]
pub(super) struct ReferenceBindings {
    targets: Vec<Target>,
}

struct Target {
    id: EntityId,
    movable: bool,
    groups: Vec<(usize, Arc<NativeGroup>)>,
}

impl Target {
    fn member(&self, field: usize) -> (&NativeGroup, usize) {
        let index = self.groups.partition_point(|(start, _)| *start <= field) - 1;
        let (start, group) = &self.groups[index];
        (group, field - start)
    }
}

impl ReferenceBindings {
    pub(super) fn resolve(
        frame: &ReferenceFrame,
        native: Option<(&NativeGroups, &World)>,
        resolve: &mut impl FnMut(&str) -> Option<(EntityId, bool)>,
    ) -> Result<Self> {
        let mut distinct = HashSet::new();
        let targets = frame
            .target_ids()
            .iter()
            .map(|name| {
                let target = resolve(name)
                    .ok_or_else(|| anyhow::anyhow!("unknown referenced scene entity {name:?}"))?;
                ensure!(
                    distinct.insert(target.0),
                    "different scene IDs resolve to the same entity {name:?}"
                );
                let mut first = 0;
                let groups = native
                    .into_iter()
                    .flat_map(|(groups, world)| groups.for_entity(world, target.0))
                    .map(|group| {
                        let start = first;
                        first += group.fields.len();
                        (start, Arc::clone(group))
                    })
                    .collect();
                Ok(Target {
                    id: target.0,
                    movable: target.1,
                    groups,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self { targets })
    }

    pub fn is_active(&self) -> bool {
        !self.targets.is_empty()
    }

    pub(super) fn configure(&self, frame: &mut ReferenceFrame) {
        for (slot, target) in self.targets.iter().enumerate() {
            frame.configure_native(
                slot,
                target
                    .groups
                    .iter()
                    .flat_map(|(_, g)| g.fields.iter().copied()),
            );
        }
    }

    pub fn sample(
        &self,
        frame: &mut ReferenceFrame,
        components: &mut ComponentAccess<'_>,
        (outlines, animation): (&ScriptOutlines, &AnimationProperties),
    ) {
        for (slot, target) in self.targets.iter().enumerate() {
            let id = target.id;
            let properties = components
                .get::<Pose>(id)
                .ok()
                .map(|p| p.script_properties(outlines.get(id)));
            frame.snapshot(slot, properties, target.movable);
            frame.snapshot_animation(slot, properties.and_then(|_| animation.get(&id)));
            for (start, group) in &target.groups {
                let indices = *start..*start + group.fields.len();
                if let Some(properties) = properties {
                    (group.sample)(components, id, properties.translation, frame, slot, indices);
                } else {
                    for index in indices {
                        frame.snapshot_native(slot, index, None);
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct ReferenceUpdates {
    moved: HashSet<EntityId>,
    tick: Option<u64>,
    poses: Vec<(EntityId, LocalTransform)>,
    styles: Vec<(EntityId, OutlineStyle)>,
}

impl ReferenceUpdates {
    pub fn begin(&mut self, tick: u64, components: &mut ComponentAccess<'_>) {
        if self.tick != Some(tick) {
            for id in self.moved.drain() {
                if let Ok(mut pose) = components.get_mut::<Pose>(id) {
                    pose.begin_script_property_tick();
                }
            }
            self.tick = Some(tick);
        }
    }

    pub fn commit(
        &mut self,
        bindings: &ReferenceBindings,
        (frame, runtime_writes, native): (&ReferenceFrame, &RuntimePropertyWrites, &NativeGroups),
        (owner, before_owner, after_owner): (EntityId, EntityProperties, EntityProperties),
        hierarchy: &mut TransformHierarchy,
        components: &mut ComponentAccess<'_>,
        (outlines, animation): (&mut ScriptOutlines, &mut AnimationProperties),
    ) -> Result<()> {
        self.poses.clear();
        self.styles.clear();
        self.stage(owner, before_owner, after_owner);
        for (slot, before, after) in frame.changes() {
            let id = bindings.targets[slot].id;
            ensure!(
                id != owner
                    || !pose_changed(before_owner, after_owner)
                    || !pose_changed(before, after),
                "the same transform was written through the attachment and its entity reference"
            );
            ensure!(
                id != owner
                    || before.outline == after.outline
                    || before_owner.outline == after_owner.outline,
                "the same outline was written through the attachment and its entity reference"
            );
            self.stage(id, before, after);
        }
        ensure!(
            self.poses.iter().all(|(id, _)| runtime_writes
                .transforms
                .binary_search_by_key(id, |(id, _)| *id)
                .is_err()),
            "the same transform was written through a runtime entity and another reference"
        );
        self.poses.extend_from_slice(&runtime_writes.transforms);
        ensure!(
            self.styles.iter().all(|(id, _)| runtime_writes
                .outlines
                .binary_search_by_key(id, |(id, _)| *id)
                .is_err()),
            "the same outline was written through a runtime entity and another reference"
        );
        for &(id, style) in &runtime_writes.outlines {
            components.get::<Pose>(id)?;
            outlines
                .get(id)
                .context("runtime entity outline is unavailable")?;
            self.styles.push((id, style));
        }
        for (slot, field, _) in frame.native_changes() {
            let target = &bindings.targets[slot];
            let (group, member) = target.member(field);
            ensure!(
                runtime_writes
                    .native
                    .binary_search_by_key(&(target.id, group.id, member), |(key, _)| *key)
                    .is_err(),
                "the same native component field was written through a runtime entity and an assigned reference"
            );
            ensure!(
                (group.present)(components, target.id),
                "referenced native component is unavailable"
            );
        }
        for &((id, component, _), _) in &runtime_writes.native {
            let group = native.get(component).expect("registered runtime component");
            ensure!(
                (group.present)(components, id),
                "runtime entity native component is unavailable"
            );
        }
        for (slot, field, _) in frame.animation_changes() {
            let id = bindings.targets[slot].id;
            ensure!(
                runtime_writes
                    .animation
                    .binary_search_by_key(&(id, field), |(key, _)| *key)
                    .is_err(),
                "the same animation input was written through a runtime entity and an assigned reference"
            );
            ensure!(
                animation
                    .get(&id)
                    .and_then(|props| props.input_at(field))
                    .is_some(),
                "referenced animation input is unavailable"
            );
        }
        for &((id, field), _) in &runtime_writes.animation {
            components.get::<Pose>(id)?;
            ensure!(
                animation
                    .get(&id)
                    .and_then(|props| props.input_at(field))
                    .is_some(),
                "runtime entity animation input is unavailable"
            );
        }
        if !self.poses.is_empty() {
            hierarchy.apply_referenced(components, &self.poses)?;
            self.moved.extend(
                self.poses
                    .iter()
                    .map(|(id, _)| *id)
                    .filter(|id| *id != owner),
            );
        }
        for &(id, style) in &self.styles {
            outlines.update(id, style);
        }
        for (slot, field, value) in frame.native_changes() {
            let target = &bindings.targets[slot];
            let (group, member) = target.member(field);
            (group.write)(components, target.id, member, value);
        }
        for &((id, component, member), value) in &runtime_writes.native {
            let group = native.get(component).expect("registered runtime component");
            (group.write)(components, id, member, value);
        }
        for (slot, field, value) in frame.animation_changes() {
            let id = bindings.targets[slot].id;
            animation
                .get_mut(&id)
                .expect("preflighted animation instance")
                .set_input_at(field, value);
        }
        for &((id, field), value) in &runtime_writes.animation {
            animation
                .get_mut(&id)
                .expect("preflighted runtime animation instance")
                .set_input_at(field, value);
        }
        Ok(())
    }

    fn stage(&mut self, id: EntityId, before: EntityProperties, after: EntityProperties) {
        if pose_changed(before, after) {
            self.poses
                .push((id, LocalTransform::from_script_properties(after)));
        }
        if before.outline != after.outline
            && let Some(style) = after.outline
        {
            self.styles.push((id, style));
        }
    }
}

fn pose_changed(before: EntityProperties, after: EntityProperties) -> bool {
    before.translation != after.translation
        || before.rotation != after.rotation
        || before.scale != after.scale
}

impl Runtime {
    pub fn uses_runtime_animation_properties(&self, rays: bool) -> bool {
        let Some(state) = self.resources.get::<ScriptState>() else {
            return false;
        };
        let triggers = state.trigger_events.enabled;
        let visual_pointer = state.visual_pointer_events.is_some();
        let world_selection = state.world_selection.is_some();
        let spawns = &state.prefab_spawns;
        #[cfg(feature = "luau")]
        if state.luau.iter().any(|attachment| {
            rays || triggers
                || visual_pointer
                || world_selection
                || spawns.enabled_for(attachment.entity)
        }) {
            return true;
        }
        #[cfg(feature = "wasm")]
        if state.wasm.iter().any(|attachment| {
            attachment.plugin.uses_runtime_component_fields()
                && (rays
                    || (triggers && attachment.plugin.uses_trigger_events())
                    || (visual_pointer && attachment.plugin.uses_visual_pointer_events())
                    || (world_selection && attachment.plugin.uses_world_selection())
                    || spawns.enabled_for(attachment.entity))
        }) {
            return true;
        }
        spawns.scripted_members().any(|member| {
            let spawn = !member.prefabs.is_empty();
            match &member.recipe {
                #[cfg(feature = "luau")]
                crate::prefab_spawn::ScriptRecipe::Luau(_) => {
                    rays || triggers || visual_pointer || world_selection || spawn
                }
                #[cfg(feature = "wasm")]
                crate::prefab_spawn::ScriptRecipe::Wasm(recipe) => recipe
                    .uses_runtime_animation_properties(
                        rays,
                        triggers,
                        visual_pointer,
                        world_selection,
                        spawn,
                    ),
            }
        })
    }

    pub fn native_script_reference_targets(&self) -> HashSet<EntityId> {
        let mut targets = HashSet::new();
        if let Some(state) = self.resources.get::<ScriptState>() {
            #[cfg(feature = "luau")]
            for attachment in &state.luau {
                targets.extend(attachment.references.targets.iter().map(|target| target.id));
            }
            #[cfg(feature = "wasm")]
            for attachment in &state.wasm {
                if attachment.plugin.uses_native_component_fields() {
                    targets.extend(attachment.references.targets.iter().map(|target| target.id));
                }
            }
        }
        targets
    }

    pub fn bind_script_entity_references(
        &mut self,
        mut resolve: impl FnMut(&str) -> Option<(EntityId, bool)>,
    ) -> Result<()> {
        ensure!(
            !self.fixed_started,
            "bind scene references before fixed updates"
        );
        let Some(mut state) = self.resources.get_mut::<ScriptState>() else {
            return Ok(());
        };
        #[cfg(feature = "luau")]
        let luau = state
            .luau
            .iter_mut()
            .map(|attachment| {
                attachment.script.with_entity_references(|frame| {
                    ReferenceBindings::resolve(
                        frame,
                        Some((&self.native_properties.groups, &self.world)),
                        &mut resolve,
                    )
                })
            })
            .collect::<Result<Vec<_>>>()?;
        #[cfg(feature = "wasm")]
        let wasm = state
            .wasm
            .iter_mut()
            .map(|attachment| {
                let native = attachment
                    .plugin
                    .uses_native_component_fields()
                    .then_some((self.native_properties.groups.as_ref(), &self.world));
                attachment.plugin.with_entity_references(|frame| {
                    ReferenceBindings::resolve(frame, native, &mut resolve)
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut any = false;
        #[cfg(feature = "luau")]
        for (attachment, bindings) in state.luau.iter_mut().zip(luau) {
            attachment
                .script
                .with_entity_references(|frame| bindings.configure(frame));
            any |= bindings.is_active();
            attachment.references = bindings;
        }
        #[cfg(feature = "wasm")]
        for (attachment, bindings) in state.wasm.iter_mut().zip(wasm) {
            attachment
                .plugin
                .with_entity_references(|frame| bindings.configure(frame));
            any |= bindings.is_active();
            attachment.references = bindings;
        }
        if any {
            self.property_topology.enable();
        }
        Ok(())
    }
}
