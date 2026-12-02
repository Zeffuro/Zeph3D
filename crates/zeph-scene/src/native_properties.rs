use std::{collections::HashMap, ops::Range, sync::Arc};

use anyhow::{Result, ensure};
use zeph_ecs::Component;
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
    pub access: Access,
    pub by_entity: HashMap<EntityId, Vec<Arc<NativeGroup>>>,
    sealed: bool,
}

impl NativeProperties {
    pub fn script_access(&mut self) -> Access {
        self.sealed = true;
        self.access.clone()
    }
}

pub(super) struct NativeGroup {
    pub fields: Vec<NativeField>,
    pub sample:
        fn(&mut ComponentAccess, EntityId, [f32; 3], &mut ReferenceFrame, usize, Range<usize>),
    pub present: fn(&mut ComponentAccess, EntityId) -> bool,
    pub write: fn(&mut ComponentAccess, EntityId, usize, PropertyValue),
}

impl Runtime {
    /// Declare referenced component access before registering script systems with the scheduler.
    pub fn register_native_script_fields<T: NativeScriptFields>(
        &mut self,
        entity: EntityId,
    ) -> Result<()> {
        let registry = &mut self.native_properties;
        ensure!(
            !self.fixed_started && !registry.sealed,
            "register native properties before attaching scripts"
        );
        let fields: Vec<_> = T::fields().collect();
        if fields.is_empty() {
            return Ok(());
        }
        let groups = registry.by_entity.entry(entity).or_default();
        ensure!(
            !groups
                .iter()
                .any(|g| g.fields[0].component == fields[0].component),
            "component fields already registered on this entity"
        );
        let access = std::mem::take(&mut registry.access);
        registry.access = if fields.iter().any(|f| f.writable) {
            access.write::<T::Component>()
        } else {
            access.read::<T::Component>()
        };
        groups.push(Arc::new(NativeGroup {
            fields,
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
            present: |components, id| components.get_mut::<T::Component>(id).is_ok(),
            write: |components, id, member, value| {
                let mut component = components
                    .get_mut::<T::Component>(id)
                    .expect("preflighted component in the same fixed system");
                T::write(&mut component, member, value);
            },
        }));
        Ok(())
    }
}
