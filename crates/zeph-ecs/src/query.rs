use std::any::{TypeId, type_name};
use std::fmt;
use std::ops::DerefMut;

use super::{Component, EntityError, EntityId, World};

pub struct Query<'w, T: Component> {
    world: u64,
    storage: hecs::QueryBorrow<'w, (hecs::Entity, &'static T)>,
}

impl<T: Component> Query<'_, T> {
    #[inline]
    pub fn iter(&mut self) -> impl Iterator<Item = (EntityId, &T)> + '_ {
        let world = self.world;
        self.storage
            .iter()
            .map(move |(entity, value)| (EntityId::new(world, entity), value))
    }
}

pub struct PairQuery<'w, A: Component, B: Component> {
    world: u64,
    storage: hecs::QueryBorrow<'w, (hecs::Entity, &'static A, &'static B)>,
}

impl<A: Component, B: Component> PairQuery<'_, A, B> {
    #[inline]
    pub fn iter(&mut self) -> impl Iterator<Item = (EntityId, &A, &B)> + '_ {
        let world = self.world;
        self.storage
            .iter()
            .map(move |(entity, a, b)| (EntityId::new(world, entity), a, b))
    }
}

/// Reuses lookup storage across calls without keeping the world borrowed.
pub struct WriteQuery<T: Component>(hecs::PreparedQuery<&'static mut T>);

impl<T: Component> Default for WriteQuery<T> {
    fn default() -> Self {
        Self(hecs::PreparedQuery::new())
    }
}

pub struct WriteView<'w, T: Component> {
    world: &'w World,
    storage: hecs::PreparedView<'w, &'static mut T>,
}

impl<T: Component> WriteView<'_, T> {
    #[inline]
    pub fn get_mut(&mut self, id: EntityId) -> Result<&mut T, EntityError> {
        let entity = self.world.resolve(id)?;
        self.storage.get_mut(entity).ok_or_else(|| {
            if self.world.storage.contains(entity) {
                EntityError::MissingComponent {
                    entity: id,
                    component: type_name::<T>(),
                }
            } else {
                EntityError::NoSuchEntity(id)
            }
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AliasedQuery {
    pub component: &'static str,
}

impl AliasedQuery {
    fn check<R: Component, W: Component>() -> Result<(), Self> {
        if TypeId::of::<R>() == TypeId::of::<W>() {
            return Err(Self {
                component: type_name::<R>(),
            });
        }
        Ok(())
    }
}

impl fmt::Display for AliasedQuery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "query aliases mutable access to {}",
            self.component
        )
    }
}

impl std::error::Error for AliasedQuery {}

impl World {
    #[inline]
    pub fn query<T: Component>(&self) -> Query<'_, T> {
        Query {
            world: self.id,
            storage: self.storage.query(),
        }
    }

    #[inline]
    pub fn query_pair<A: Component, B: Component>(&self) -> PairQuery<'_, A, B> {
        PairQuery {
            world: self.id,
            storage: self.storage.query(),
        }
    }

    #[inline]
    pub fn for_each_mut<T: Component>(&mut self, mut visit: impl FnMut(EntityId, &mut T)) {
        for (entity, value) in self.storage.query_mut::<(hecs::Entity, &mut T)>() {
            visit(EntityId::new(self.id, entity), value);
        }
    }

    #[inline]
    pub fn for_each_read_write<R: Component, W: Component>(
        &mut self,
        mut visit: impl FnMut(EntityId, &R, &mut W),
    ) -> Result<(), AliasedQuery> {
        AliasedQuery::check::<R, W>()?;
        for (entity, read, write) in self.storage.query_mut::<(hecs::Entity, &R, &mut W)>() {
            visit(EntityId::new(self.id, entity), read, write);
        }
        Ok(())
    }

    pub fn shared_access(&mut self) -> SharedAccess<'_> {
        SharedAccess(self)
    }
}

/// Borrows the world without allowing structural changes. Mutable operations use runtime borrows.
/// Hold shared access only across operations with disjoint writes.
pub struct SharedAccess<'w>(&'w World);

impl SharedAccess<'_> {
    /// Borrows all components of this type until the callback returns.
    #[inline]
    pub fn with_write_view<T: Component, R>(
        &self,
        query: &mut WriteQuery<T>,
        visit: impl FnOnce(WriteView<'_, T>) -> R,
    ) -> R {
        let mut borrow = query.0.query(&self.0.storage);
        visit(WriteView {
            world: self.0,
            storage: borrow.view(),
        })
    }

    pub fn query<T: Component>(&self) -> Query<'_, T> {
        self.0.query()
    }

    pub fn query_pair<A: Component, B: Component>(&self) -> PairQuery<'_, A, B> {
        self.0.query_pair()
    }

    pub fn get<T: Component>(
        &self,
        id: EntityId,
    ) -> Result<impl std::ops::Deref<Target = T> + '_, EntityError> {
        self.0.get(id)
    }

    pub fn get_mut<T: Component>(
        &self,
        id: EntityId,
    ) -> Result<impl DerefMut<Target = T> + '_, EntityError> {
        self.0.get_shared_mut(id)
    }

    #[inline]
    pub fn for_each_mut<T: Component>(&self, mut visit: impl FnMut(EntityId, &mut T)) {
        let mut query = self.0.storage.query::<(hecs::Entity, &mut T)>();
        for (entity, value) in query.iter() {
            visit(EntityId::new(self.0.id, entity), value);
        }
    }

    #[inline]
    pub fn for_each_read_write<R: Component, W: Component>(
        &self,
        mut visit: impl FnMut(EntityId, &R, &mut W),
    ) -> Result<(), AliasedQuery> {
        AliasedQuery::check::<R, W>()?;
        let mut query = self.0.storage.query::<(hecs::Entity, &R, &mut W)>();
        for (entity, read, write) in query.iter() {
            visit(EntityId::new(self.0.id, entity), read, write);
        }
        Ok(())
    }
}
