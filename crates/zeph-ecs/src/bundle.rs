use std::any::TypeId;

use super::{Component, EntityId, World};

pub trait Bundle: private::Sealed {}

impl<T: private::Sealed> Bundle for T {}

mod private {
    use super::{EntityId, World};

    pub trait Sealed {
        fn spawn_into(self, world: &mut World) -> EntityId;
    }
}

macro_rules! impl_bundle {
    ($($component:ident),*) => {
        impl<$($component: Component),*> private::Sealed for ($($component,)*) {
            #[inline]
            fn spawn_into(self, world: &mut World) -> EntityId {
                let types: &[TypeId] = &[$(TypeId::of::<$component>()),*];
                for (index, id) in types.iter().enumerate() {
                    assert!(!types[..index].contains(id), "duplicate component in spawn bundle");
                }
                let entity = world.storage.spawn(self);
                world.changed_structure();
                EntityId::new(world.id, entity)
            }
        }
    };
}

impl_bundle!();
impl_bundle!(A);
impl_bundle!(A, B);
impl_bundle!(A, B, C);
impl_bundle!(A, B, C, D);
impl_bundle!(A, B, C, D, E);
impl_bundle!(A, B, C, D, E, F);
impl_bundle!(A, B, C, D, E, F, G);
impl_bundle!(A, B, C, D, E, F, G, H);
