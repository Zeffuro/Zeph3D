#![forbid(unsafe_code)]

mod bundle;
mod query;

use std::any::type_name;
use std::fmt;
use std::num::NonZeroU64;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

pub use bundle::Bundle;
pub use query::{AliasedQuery, PairQuery, Query, SharedAccess, WriteQuery, WriteView};

pub trait Component: Send + Sync + 'static {}

impl<T: Send + Sync + 'static> Component for T {}

/// A runtime handle valid for one entity generation in the world that created it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EntityId {
    world: u64,
    generation_and_slot: NonZeroU64,
}

impl EntityId {
    fn new(world: u64, entity: hecs::Entity) -> Self {
        Self {
            world,
            generation_and_slot: entity.to_bits(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntityError {
    ForeignWorld(EntityId),
    NoSuchEntity(EntityId),
    MissingComponent {
        entity: EntityId,
        component: &'static str,
    },
}

impl EntityError {
    fn from_storage<T: Component>(entity: EntityId, error: hecs::ComponentError) -> Self {
        match error {
            hecs::ComponentError::NoSuchEntity => Self::NoSuchEntity(entity),
            hecs::ComponentError::MissingComponent(_) => Self::MissingComponent {
                entity,
                component: type_name::<T>(),
            },
        }
    }
}

impl fmt::Display for EntityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ForeignWorld(entity) => write!(formatter, "{entity:?} belongs to another world"),
            Self::NoSuchEntity(entity) => write!(formatter, "{entity:?} is no longer live"),
            Self::MissingComponent { entity, component } => {
                write!(formatter, "{entity:?} has no {component} component")
            }
        }
    }
}

impl std::error::Error for EntityError {}

pub struct World {
    id: u64,
    structure_revision: u64,
    storage: hecs::World,
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    pub fn new() -> Self {
        static NEXT_WORLD: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_WORLD
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("world handle space exhausted");
        Self {
            id,
            structure_revision: 0,
            storage: hecs::World::new(),
        }
    }

    pub fn len(&self) -> u32 {
        self.storage.len()
    }

    pub fn is_empty(&self) -> bool {
        self.storage.is_empty()
    }

    /// Changes on spawn, despawn, insertion (including replacement) and removal, not in-place edits.
    pub fn structure_revision(&self) -> u64 {
        self.structure_revision
    }

    fn changed_structure(&mut self) {
        self.structure_revision = self.structure_revision.wrapping_add(1);
    }

    /// Spawn from a tuple of distinct component types. Duplicate types panic before insertion.
    pub fn spawn(&mut self, components: impl Bundle) -> EntityId {
        components.spawn_into(self)
    }

    pub fn despawn(&mut self, id: EntityId) -> Result<(), EntityError> {
        let entity = self.resolve(id)?;
        self.storage
            .despawn(entity)
            .map_err(|_| EntityError::NoSuchEntity(id))?;
        self.changed_structure();
        Ok(())
    }

    pub fn contains(&self, id: EntityId) -> bool {
        self.resolve(id)
            .is_ok_and(|entity| self.storage.contains(entity))
    }

    /// Set a component, replacing the previous value if present.
    pub fn insert<T: Component>(&mut self, id: EntityId, value: T) -> Result<(), EntityError> {
        let entity = self.resolve(id)?;
        self.storage
            .insert_one(entity, value)
            .map_err(|_| EntityError::NoSuchEntity(id))?;
        self.changed_structure();
        Ok(())
    }

    pub fn remove<T: Component>(&mut self, id: EntityId) -> Result<T, EntityError> {
        let entity = self.resolve(id)?;
        let value = self
            .storage
            .remove_one::<T>(entity)
            .map_err(|error| EntityError::from_storage::<T>(id, error))?;
        self.changed_structure();
        Ok(value)
    }

    pub fn get<T: Component>(
        &self,
        id: EntityId,
    ) -> Result<impl Deref<Target = T> + '_, EntityError> {
        let entity = self.resolve(id)?;
        self.storage
            .get::<&T>(entity)
            .map_err(|error| EntityError::from_storage::<T>(id, error))
    }

    pub fn get_mut<T: Component>(
        &mut self,
        id: EntityId,
    ) -> Result<impl DerefMut<Target = T> + '_, EntityError> {
        self.get_shared_mut(id)
    }

    fn get_shared_mut<T: Component>(
        &self,
        id: EntityId,
    ) -> Result<impl DerefMut<Target = T> + '_, EntityError> {
        let entity = self.resolve(id)?;
        self.storage
            .get::<&mut T>(entity)
            .map_err(|error| EntityError::from_storage::<T>(id, error))
    }

    fn resolve(&self, id: EntityId) -> Result<hecs::Entity, EntityError> {
        if id.world != self.id {
            return Err(EntityError::ForeignWorld(id));
        }
        Ok(hecs::Entity::from_bits(id.generation_and_slot.get())
            .expect("entity bits were created by the storage"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structural_revision_tracks_replacements_and_recycling() {
        let mut world = World::new();
        let mut revision = world.structure_revision();
        let mut changed = |world: &World| {
            assert_ne!(world.structure_revision(), revision);
            revision = world.structure_revision();
        };
        let id = world.spawn((1_u32,));
        changed(&world);
        let before = world.structure_revision();
        *world.get_mut::<u32>(id).unwrap() = 2;
        assert!(world.remove::<bool>(id).is_err());
        assert_eq!(world.structure_revision(), before);
        world.insert(id, 3_u32).unwrap();
        changed(&world);
        assert_eq!(world.remove::<u32>(id).unwrap(), 3);
        changed(&world);
        world.despawn(id).unwrap();
        changed(&world);
        world.spawn(());
        changed(&world);
    }

    #[test]
    fn stale_handle_cannot_access_recycled_slot() {
        let mut world = World::new();
        let stale = world.spawn((10_u32,));
        world.despawn(stale).unwrap();
        let live = world.spawn((20_u32,));
        assert_eq!(
            world.resolve(stale).unwrap().id(),
            world.resolve(live).unwrap().id()
        );
        assert_ne!(stale, live);
        assert!(!world.contains(stale));
        assert!(
            matches!(world.get::<u32>(stale), Err(EntityError::NoSuchEntity(id)) if id == stale)
        );
        assert_eq!(
            world.insert(stale, 30_u32),
            Err(EntityError::NoSuchEntity(stale))
        );
        assert_eq!(
            world.remove::<u32>(stale),
            Err(EntityError::NoSuchEntity(stale))
        );
        assert_eq!(world.despawn(stale), Err(EntityError::NoSuchEntity(stale)));
        assert_eq!(*world.get::<u32>(live).unwrap(), 20);
    }
}
