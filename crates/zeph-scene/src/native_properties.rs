use std::{collections::BTreeMap, ops::Range, sync::Arc};

use anyhow::{Result, ensure};
use zeph_ecs::{Component, World};
use zeph_gameplay::properties::{PropertyValue, ReferenceFrame, references::NativeField};
use zeph_schedule::{Access, ComponentAccess};

use crate::{EntityId, Runtime};

pub trait NativeScriptFields {
    type Component: Component;

    fn fields() -> impl Iterator<Item = NativeField>;
    fn read(value: &Self::Component, member: usize, translation: [f32; 3]) -> PropertyValue;
    fn write(value: &mut Self::Component, member: usize, new_value: PropertyValue);
}

#[derive(Default)]
pub(super) struct NativeProperties {
    access: Access,
    pub groups: Arc<NativeGroups>,
    sealed: bool,
}

impl NativeProperties {
    pub fn script_access(&mut self) -> (Access, Arc<NativeGroups>) {
        self.sealed = true;
        (self.access.clone(), Arc::clone(&self.groups))
    }
}

#[derive(Default)]
pub(super) struct NativeGroups(BTreeMap<&'static str, Arc<NativeGroup>>);

impl NativeGroups {
    pub fn get(&self, id: &str) -> Option<&NativeGroup> {
        self.0.get(id).map(Arc::as_ref)
    }

    pub fn for_entity(
        &self,
        world: &World,
        entity: EntityId,
    ) -> impl Iterator<Item = &Arc<NativeGroup>> {
        self.0
            .values()
            .filter(move |group| (group.attached)(world, entity))
    }
}

pub(super) struct NativeGroup {
    pub id: &'static str,
    pub fields: Vec<NativeField>,
    attached: fn(&World, EntityId) -> bool,
    pub present: fn(&mut ComponentAccess, EntityId) -> bool,
    pub sample:
        fn(&mut ComponentAccess, EntityId, [f32; 3], &mut ReferenceFrame, usize, Range<usize>),
    pub read: fn(&mut ComponentAccess, EntityId, usize, [f32; 3]) -> Option<PropertyValue>,
    pub write: fn(&mut ComponentAccess, EntityId, usize, PropertyValue),
}

impl NativeGroup {
    pub fn field(&self, id: &str) -> Option<usize> {
        self.fields.iter().position(|field| field.id == id)
    }
}

impl Runtime {
    /// Declare a component's script fields before installing the script systems.
    pub fn register_native_script_fields<T: NativeScriptFields>(&mut self) -> Result<()> {
        let registry = &mut self.native_properties;
        ensure!(
            !self.fixed_started && !registry.sealed,
            "register native properties before attaching scripts"
        );
        let fields: Vec<_> = T::fields().collect();
        let Some(id) = fields.first().map(|field| field.component) else {
            return Ok(());
        };
        let groups = &mut Arc::get_mut(&mut registry.groups)
            .expect("script component catalog is sealed before sharing")
            .0;
        ensure!(
            !groups.contains_key(id) && fields.iter().all(|field| field.component == id),
            "duplicate or inconsistent script fields for {id:?}"
        );
        let access = std::mem::take(&mut registry.access);
        registry.access = if fields.iter().any(|f| f.writable) {
            access.write::<T::Component>()
        } else {
            access.read::<T::Component>()
        };
        groups.insert(
            id,
            Arc::new(NativeGroup {
                id,
                fields,
                attached: |world, id| world.get::<T::Component>(id).is_ok(),
                present: |components, id| components.get::<T::Component>(id).is_ok(),
                sample: |components, id, translation, frame, slot, indices| {
                    let component = components.get::<T::Component>(id).ok();
                    for (member, index) in indices.enumerate() {
                        frame.snapshot_native(
                            slot,
                            index,
                            component
                                .as_ref()
                                .map(|value| T::read(value, member, translation)),
                        );
                    }
                },
                read: |components, id, member, translation| {
                    let component = components.get::<T::Component>(id).ok()?;
                    Some(T::read(&component, member, translation))
                },
                write: |components, id, member, value| {
                    let mut component = components
                        .get_mut::<T::Component>(id)
                        .expect("preflighted component in the same fixed system");
                    T::write(&mut component, member, value);
                },
            }),
        );
        Ok(())
    }
}
