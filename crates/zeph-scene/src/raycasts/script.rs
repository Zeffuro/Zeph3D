use std::{
    cell::RefCell,
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

use scoped_tls_hkt::scoped_thread_local;
use zeph_gameplay::{
    OutlineStyle,
    properties::{
        ANIMATION_COMPONENT_ID, ANIMATION_STATE_FIELD, AnimationInputValue, EntityProperties,
        PropertyKey, PropertyValue,
    },
    runtime_entities::{
        RayError, RayHit3d, RayQuery3d, RuntimeEntity, SpawnError, TriggerEvent, WorldSelection,
        host, visual_pointer_events::Event as VisualPointerEvent,
    },
};
use zeph_schedule::ComponentAccess;

use super::RaycastSource3d;
use crate::{
    AnimationProperties, EntityId, LocalTransform, Pose, native_properties::NativeGroups,
    prefab_spawn::SpawnState, script_properties::TransformHierarchy, script_state::ScriptOutlines,
    script_state::WorldSelectionIds, trigger_events::PendingTriggerEvent,
    visual_pointer_events::PointerChanges,
};

scoped_thread_local!(static SOURCE: for<'a> &'a dyn RaycastSource3d);

/// Borrow the renderer's physics world for the scene's synchronous fixed systems.
pub fn with_ray_source<R>(source: &dyn RaycastSource3d, run: impl FnOnce() -> R) -> R {
    SOURCE.set(source, run)
}

pub(crate) fn has_source() -> bool {
    SOURCE.is_set()
}

#[derive(Default)]
struct Handles {
    by_id: HashMap<EntityId, RuntimeEntity>,
    by_handle: HashMap<RuntimeEntity, EntityId>,
}

impl Handles {
    fn intern(&mut self, id: EntityId) -> Option<RuntimeEntity> {
        if let Some(&known) = self.by_id.get(&id) {
            return Some(known);
        }
        let handle = allocate_runtime_entity()?;
        self.bind(id, handle);
        Some(handle)
    }

    fn bind(&mut self, id: EntityId, handle: RuntimeEntity) {
        self.by_id.insert(id, handle);
        self.by_handle.insert(handle, id);
    }
}

pub(crate) fn allocate_runtime_entity() -> Option<RuntimeEntity> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let token = NEXT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .ok()?;
    RuntimeEntity::from_opaque(token)
}

#[derive(Default)]
pub(crate) struct RuntimeEntityState {
    handles: HashMap<EntityId, Handles>,
    writes: RuntimePropertyWrites,
}

#[derive(Default)]
pub(crate) struct RuntimePropertyWrites {
    pub transforms: Vec<(EntityId, LocalTransform)>,
    pub outlines: Vec<(EntityId, OutlineStyle)>,
    pub animation: Vec<((EntityId, usize), AnimationInputValue)>,
    pub native: Vec<((EntityId, &'static str, usize), PropertyValue)>,
}

impl RuntimePropertyWrites {
    pub fn is_empty(&self) -> bool {
        self.transforms.is_empty()
            && self.outlines.is_empty()
            && self.animation.is_empty()
            && self.native.is_empty()
    }
}

impl RuntimeEntityState {
    pub fn run<R>(
        &mut self,
        owner: Option<EntityId>,
        components: &mut ComponentAccess<'_>,
        (outlines, animation, hierarchy, native): (
            &ScriptOutlines,
            &AnimationProperties,
            &TransformHierarchy,
            &NativeGroups,
        ),
        (triggers, pointer_source, world_selection): (
            Option<&[PendingTriggerEvent]>,
            Option<PointerChanges>,
            Option<WorldSelectionIds>,
        ),
        prefab_spawns: &mut SpawnState,
        run: impl FnOnce() -> R,
    ) -> R {
        self.writes.transforms.clear();
        self.writes.outlines.clear();
        self.writes.animation.clear();
        self.writes.native.clear();
        match owner {
            Some(owner) => {
                let context = Query {
                    call: RefCell::new(Invocation {
                        owner,
                        handles: &mut self.handles,
                        writes: &mut self.writes,
                        components,
                        outlines,
                        prefab_spawns,
                    }),
                    animation,
                    hierarchy,
                    native,
                    triggers,
                    pointer_source,
                    world_selection,
                };
                host::with_queries(&context, run)
            }
            None => run(),
        }
    }

    pub fn writes(&self) -> &RuntimePropertyWrites {
        &self.writes
    }

    pub fn has_handles(&self, owner: EntityId) -> bool {
        self.handles
            .get(&owner)
            .is_some_and(|handles| !handles.by_id.is_empty())
    }

    pub(crate) fn bind_handle(&mut self, owner: EntityId, id: EntityId, handle: RuntimeEntity) {
        self.handles.entry(owner).or_default().bind(id, handle);
    }

    pub(crate) fn retire_handles(&mut self, id: EntityId) {
        self.handles.remove(&id);
        self.handles.retain(|_, handles| {
            if let Some(token) = handles.by_id.remove(&id) {
                handles.by_handle.remove(&token);
            }
            !handles.by_id.is_empty()
        });
    }
}

struct Invocation<'a, 'world> {
    owner: EntityId,
    handles: &'a mut HashMap<EntityId, Handles>,
    writes: &'a mut RuntimePropertyWrites,
    components: &'a mut ComponentAccess<'world>,
    outlines: &'a ScriptOutlines,
    prefab_spawns: &'a mut SpawnState,
}

impl Invocation<'_, '_> {
    fn handle(&mut self, id: EntityId) -> Option<RuntimeEntity> {
        self.components.get::<Pose>(id).ok()?;
        self.handles.entry(self.owner).or_default().intern(id)
    }

    fn id(&self, token: RuntimeEntity) -> Option<EntityId> {
        self.handles
            .get(&self.owner)?
            .by_handle
            .get(&token)
            .copied()
    }

    fn resolve(&mut self, token: RuntimeEntity) -> Option<EntityId> {
        let id = self.id(token)?;
        self.components.get::<Pose>(id).ok()?;
        Some(id)
    }

    fn translation(&mut self, id: EntityId) -> Option<[f32; 3]> {
        Some(
            self.components
                .get::<Pose>(id)
                .ok()?
                .current
                .translation
                .to_array(),
        )
    }

    fn pending_transform(&self, id: EntityId) -> Option<LocalTransform> {
        let writes = &self.writes.transforms;
        let index = writes.binary_search_by_key(&id, |(id, _)| *id).ok()?;
        Some(writes[index].1)
    }

    fn current_properties(&mut self, id: EntityId) -> Option<EntityProperties> {
        let pose = self.components.get::<Pose>(id).ok()?;
        Some(pose.script_properties(self.outlines.get(id)))
    }
}

struct Query<'a, 'world> {
    call: RefCell<Invocation<'a, 'world>>,
    animation: &'a AnimationProperties,
    hierarchy: &'a TransformHierarchy,
    native: &'a NativeGroups,
    triggers: Option<&'a [PendingTriggerEvent]>,
    pointer_source: Option<PointerChanges>,
    world_selection: Option<WorldSelectionIds>,
}

fn stage<K: Ord, V: Copy + PartialEq>(rows: &mut Vec<(K, V)>, key: K, value: V, before: V) {
    match (
        rows.binary_search_by(|(current, _)| current.cmp(&key)),
        value == before,
    ) {
        (Ok(index), true) => {
            rows.remove(index);
        }
        (Ok(index), false) => rows[index].1 = value,
        (Err(index), false) => rows.insert(index, (key, value)),
        (Err(_), true) => {}
    }
}

impl host::QueryContext for Query<'_, '_> {
    fn cast_ray_3d(&self, ray: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
        if !SOURCE.is_set() {
            return Err(RayError::Unavailable);
        }
        let mut call = self.call.borrow_mut();
        let hit = SOURCE
            .with(|source| source.cast(ray, call.owner))
            .map_err(|_| RayError::InvalidQuery)?;
        Ok(hit.map(|hit| {
            let entity = hit.entity.and_then(|id| call.handle(id));
            RayHit3d {
                entity,
                position: hit.position,
                normal: hit.normal,
                distance: hit.distance,
            }
        }))
    }

    fn translation(&self, handle: RuntimeEntity) -> Option<[f32; 3]> {
        let mut call = self.call.borrow_mut();
        let id = call.id(handle)?;
        if let Some(transform) = call.pending_transform(id) {
            return Some(transform.translation.to_array());
        }
        call.translation(id)
    }

    fn set_outline_enabled(&self, handle: RuntimeEntity, enabled: bool) -> bool {
        self.set_property(
            handle,
            PropertyKey::OutlineEnabled,
            PropertyValue::Bool(enabled),
        )
        .is_ok()
    }

    fn property(&self, handle: RuntimeEntity, key: PropertyKey) -> Option<PropertyValue> {
        let mut call = self.call.borrow_mut();
        let id = call.id(handle)?;
        let mut properties = call.current_properties(id)?;
        if key.is_outline() {
            let writes = &call.writes.outlines;
            if let Ok(index) = writes.binary_search_by_key(&id, |(id, _)| *id) {
                properties.outline = Some(writes[index].1);
            }
        } else if let Some(transform) = call.pending_transform(id) {
            transform.copy_into_script_properties(&mut properties);
        }
        properties.get(key)
    }

    fn set_property(
        &self,
        handle: RuntimeEntity,
        key: PropertyKey,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        let mut call = self.call.borrow_mut();
        let id = call.id(handle).ok_or("runtime entity is unavailable")?;
        let mut properties = call
            .current_properties(id)
            .ok_or("runtime entity is unavailable")?;
        if !key.is_outline() {
            if !self.hierarchy.runtime_transform_writable(id) {
                return Err("runtime entity transform is read-only for this branch");
            }
            let before = LocalTransform::from_script_properties(properties);
            if let Some(transform) = call.pending_transform(id) {
                transform.copy_into_script_properties(&mut properties);
            }
            properties.set(key, value)?;
            stage(
                &mut call.writes.transforms,
                id,
                LocalTransform::from_script_properties(properties),
                before,
            );
            return Ok(());
        }
        let before = properties
            .outline
            .ok_or("entity has no supported outline")?;
        let writes = &mut call.writes.outlines;
        if let Ok(index) = writes.binary_search_by_key(&id, |(id, _)| *id) {
            properties.outline = Some(writes[index].1);
        }
        properties.set(key, value)?;
        stage(
            writes,
            id,
            properties.outline.expect("validated outline"),
            before,
        );
        Ok(())
    }

    fn has_component(&self, handle: RuntimeEntity, component: &str) -> bool {
        let mut call = self.call.borrow_mut();
        let Some(id) = call.resolve(handle) else {
            return false;
        };
        match component {
            "zeph/transform" => true,
            "zeph/outline" => call.outlines.get(id).is_some(),
            ANIMATION_COMPONENT_ID => self.animation.contains_key(&id),
            _ => self
                .native
                .get(component)
                .is_some_and(|group| (group.present)(call.components, id)),
        }
    }

    fn has_component_field(&self, handle: RuntimeEntity, component: &str, field: &str) -> bool {
        if PropertyKey::resolve(component, field).is_some() {
            return self.has_component(handle, component);
        }
        let mut call = self.call.borrow_mut();
        let Some(id) = call.resolve(handle) else {
            return false;
        };
        if component == ANIMATION_COMPONENT_ID {
            return self.animation.get(&id).is_some_and(|animation| {
                field == ANIMATION_STATE_FIELD || animation.input_index(field).is_some()
            });
        }
        self.native.get(component).is_some_and(|group| {
            group.field(field).is_some() && (group.present)(call.components, id)
        })
    }

    fn component_property(
        &self,
        handle: RuntimeEntity,
        component: &str,
        field: &str,
    ) -> Option<PropertyValue> {
        if let Some(key) = PropertyKey::resolve(component, field) {
            return self.property(handle, key);
        }
        let mut call = self.call.borrow_mut();
        if component != ANIMATION_COMPONENT_ID {
            let id = call.id(handle)?;
            let group = self.native.get(component)?;
            let member = group.field(field)?;
            let translation = call.translation(id)?;
            let key = (id, group.id, member);
            if let Ok(index) = call
                .writes
                .native
                .binary_search_by_key(&key, |(key, _)| *key)
            {
                return Some(call.writes.native[index].1);
            }
            return (group.read)(call.components, id, member, translation);
        }
        let id = call.resolve(handle)?;
        let animation = self.animation.get(&id)?;
        let index = animation.input_index(field)?;
        let writes = &call.writes.animation;
        let value = writes
            .binary_search_by_key(&(id, index), |(key, _)| *key)
            .ok()
            .map_or_else(|| animation.input_at(index), |index| Some(writes[index].1))?;
        Some(value.property())
    }

    fn component_text(&self, handle: RuntimeEntity, component: &str, field: &str) -> Option<&str> {
        if (component, field) != (ANIMATION_COMPONENT_ID, ANIMATION_STATE_FIELD) {
            return None;
        }
        let id = self.call.borrow_mut().resolve(handle)?;
        Some(&self.animation.get(&id)?.state)
    }

    fn set_component_property(
        &self,
        handle: RuntimeEntity,
        component: &str,
        field: &str,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        if let Some(key) = PropertyKey::resolve(component, field) {
            return self.set_property(handle, key, value);
        }
        let mut call = self.call.borrow_mut();
        let unavailable = "runtime entity is unavailable";
        if component != ANIMATION_COMPONENT_ID {
            let id = call.id(handle).ok_or(unavailable)?;
            let translation = call.translation(id).ok_or(unavailable)?;
            let missing = "referenced component field is unavailable";
            let group = self.native.get(component).ok_or(missing)?;
            let member = group.field(field).ok_or(missing)?;
            group.fields[member].validate_write(value)?;
            let before = (group.read)(call.components, id, member, translation).ok_or(missing)?;
            stage(
                &mut call.writes.native,
                (id, group.id, member),
                value,
                before,
            );
            return Ok(());
        }
        let id = call.resolve(handle).ok_or(unavailable)?;
        let animation = self
            .animation
            .get(&id)
            .ok_or("referenced component field is unavailable")?;
        if field == ANIMATION_STATE_FIELD {
            return Err("referenced component field is read-only");
        }
        let index = animation
            .input_index(field)
            .ok_or("referenced component field is unavailable")?;
        let before = animation.input_at(index).expect("resolved animation input");
        stage(
            &mut call.writes.animation,
            (id, index),
            before.apply(value)?,
            before,
        );
        Ok(())
    }

    fn child(&self, handle: RuntimeEntity, index: usize) -> Option<RuntimeEntity> {
        let mut call = self.call.borrow_mut();
        let parent = call.resolve(handle)?;
        call.handle(self.hierarchy.child(parent, index)?)
    }

    fn has_trigger_source(&self) -> bool {
        self.triggers.is_some()
    }

    fn trigger_event_count(&self) -> usize {
        self.triggers.map_or(0, <[_]>::len)
    }

    fn trigger_event(&self, index: usize) -> Option<TriggerEvent> {
        let source = self.triggers?.get(index)?;
        let mut call = self.call.borrow_mut();
        Some(TriggerEvent {
            phase: source.phase,
            trigger_entity: source.trigger_entity.and_then(|id| call.handle(id)),
            actor: source.actor.and_then(|id| call.handle(id)),
        })
    }

    fn trigger_id(&self, index: usize) -> Option<&str> {
        Some(&self.triggers?.get(index)?.trigger)
    }

    fn has_visual_pointer_source(&self) -> bool {
        self.pointer_source.is_some()
    }

    fn visual_pointer_event(&self, index: usize) -> Option<VisualPointerEvent> {
        let (phase, entity) = self.pointer_source?.at(index)?;
        Some(VisualPointerEvent {
            phase,
            entity: self.call.borrow_mut().handle(entity),
        })
    }

    fn world_selection(&self) -> Option<WorldSelection> {
        let selection = self.world_selection?;
        let mut call = self.call.borrow_mut();
        Some(WorldSelection {
            focused: selection.focused.and_then(|id| call.handle(id)),
            activated: selection.activated.and_then(|id| call.handle(id)),
        })
    }

    fn spawn_prefab(&self, prefab: &str, position: [f32; 3]) -> Result<RuntimeEntity, SpawnError> {
        let mut call = self.call.borrow_mut();
        let owner = call.owner;
        call.prefab_spawns.spawn(owner, prefab, position.into())
    }

    fn despawn_prefab(&self, entity: RuntimeEntity) -> bool {
        let mut call = self.call.borrow_mut();
        let owner = call.owner;
        call.prefab_spawns.despawn(owner, entity)
    }
}

#[cfg(all(test, feature = "luau"))]
mod tests;
