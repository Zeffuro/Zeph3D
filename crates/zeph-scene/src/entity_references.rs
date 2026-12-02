use std::{collections::HashSet, sync::Arc};

use anyhow::{Result, ensure};
use glam::Vec3;
use zeph_gameplay::{
    OutlineStyle,
    properties::{EntityProperties, ReferenceFrame},
};
use zeph_schedule::ComponentAccess;

use crate::{
    EntityId, LocalTransform, Pose, Runtime,
    native_properties::{NativeGroup, NativeProperties},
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
    fn resolve(
        frame: &ReferenceFrame,
        native: Option<&NativeProperties>,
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
                    .and_then(|n| n.by_entity.get(&target.0))
                    .into_iter()
                    .flatten()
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

    fn configure(&self, frame: &mut ReferenceFrame) {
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
        outlines: &ScriptOutlines,
    ) {
        for (slot, target) in self.targets.iter().enumerate() {
            let id = target.id;
            let properties = components
                .get::<Pose>(id)
                .ok()
                .map(|p| p.script_properties(outlines.get(id)));
            frame.snapshot(slot, properties, target.movable);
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
        frame: &ReferenceFrame,
        (owner, before_owner, after_owner): (EntityId, EntityProperties, EntityProperties),
        hierarchy: &mut TransformHierarchy,
        components: &mut ComponentAccess<'_>,
        outlines: &mut ScriptOutlines,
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
        for (slot, field, _) in frame.native_changes() {
            let target = &bindings.targets[slot];
            let (group, _) = target.member(field);
            ensure!(
                (group.present)(components, target.id),
                "referenced native component is unavailable"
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
        Ok(())
    }

    fn stage(&mut self, id: EntityId, before: EntityProperties, after: EntityProperties) {
        if pose_changed(before, after) {
            self.poses.push((
                id,
                LocalTransform {
                    translation: Vec3::from_array(after.translation),
                    rotation: after.rotation,
                    scale: Vec3::from_array(after.scale),
                },
            ));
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
                    ReferenceBindings::resolve(frame, Some(&self.native_properties), &mut resolve)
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
                    .then_some(&self.native_properties);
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
