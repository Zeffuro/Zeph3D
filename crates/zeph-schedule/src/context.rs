use std::any::{TypeId, type_name};
use std::fmt;
use std::ops::{Deref, DerefMut};

use zeph_ecs::{
    AliasedQuery, Component, EntityError, EntityId, PairQuery, Query, SharedAccess, World,
    WriteQuery,
};

use crate::{Access, AccessKind, AccessMode, SystemTime};

#[derive(Debug)]
pub enum SystemError {
    Undeclared {
        kind: AccessKind,
        mode: AccessMode,
        type_name: &'static str,
    },
    MissingResource(&'static str),
    Entity(EntityError),
    AliasedQuery(AliasedQuery),
    Execution(Box<dyn std::error::Error + Send + Sync>),
}

impl fmt::Display for SystemError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undeclared {
                kind,
                mode,
                type_name,
            } => write!(
                formatter,
                "undeclared {kind:?} {mode:?} access to {type_name}"
            ),
            Self::MissingResource(name) => write!(formatter, "missing resource {name}"),
            Self::Entity(error) => error.fmt(formatter),
            Self::AliasedQuery(error) => error.fmt(formatter),
            Self::Execution(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SystemError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Entity(error) => Some(error),
            Self::AliasedQuery(error) => Some(error),
            Self::Execution(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

impl From<EntityError> for SystemError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl From<AliasedQuery> for SystemError {
    fn from(error: AliasedQuery) -> Self {
        Self::AliasedQuery(error)
    }
}

pub struct Resources {
    world: World,
    entity: EntityId,
}

impl Default for Resources {
    fn default() -> Self {
        Self::new()
    }
}

impl Resources {
    pub fn new() -> Self {
        let mut world = World::new();
        let entity = world.spawn(());
        Self { world, entity }
    }

    pub fn insert<T: Component>(&mut self, value: T) {
        self.world
            .insert(self.entity, value)
            .expect("resource entity is live");
    }

    pub fn get<T: Component>(&self) -> Option<impl Deref<Target = T> + '_> {
        self.world.get::<T>(self.entity).ok()
    }

    pub fn get_mut<T: Component>(&mut self) -> Option<impl DerefMut<Target = T> + '_> {
        self.world.get_mut::<T>(self.entity).ok()
    }

    pub fn with_pair_mut<A: Component, B: Component, R>(
        &mut self,
        use_pair: impl FnOnce(&mut A, &mut B) -> R,
    ) -> Option<R> {
        if TypeId::of::<A>() == TypeId::of::<B>() {
            return None;
        }
        let world = self.world.shared_access();
        let mut a = world.get_mut::<A>(self.entity).ok()?;
        let mut b = world.get_mut::<B>(self.entity).ok()?;
        Some(use_pair(&mut a, &mut b))
    }

    pub(crate) fn share(&mut self) -> SharedResources<'_> {
        SharedResources {
            world: self.world.shared_access(),
            entity: self.entity,
        }
    }
}

pub(crate) struct SharedResources<'a> {
    world: SharedAccess<'a>,
    entity: EntityId,
}

pub struct SystemContext<'a> {
    pub components: ComponentAccess<'a>,
    pub resources: ResourceAccess<'a>,
    time: SystemTime,
}

impl<'a> SystemContext<'a> {
    pub(crate) fn new(
        world: &'a SharedAccess<'a>,
        resources: &'a SharedResources<'a>,
        access: &'a Access,
        time: SystemTime,
    ) -> Self {
        Self {
            components: ComponentAccess { world, access },
            resources: ResourceAccess { resources, access },
            time,
        }
    }

    pub fn time(&self) -> SystemTime {
        self.time
    }
}

pub struct ComponentAccess<'a> {
    world: &'a SharedAccess<'a>,
    access: &'a Access,
}

impl ComponentAccess<'_> {
    pub fn get<T: Component>(
        &mut self,
        entity: EntityId,
    ) -> Result<impl Deref<Target = T> + '_, SystemError> {
        self.access
            .require::<T>(AccessKind::Component, AccessMode::Read)?;
        Ok(self.world.get::<T>(entity)?)
    }

    pub fn get_mut<T: Component>(
        &mut self,
        entity: EntityId,
    ) -> Result<impl DerefMut<Target = T> + '_, SystemError> {
        self.access
            .require::<T>(AccessKind::Component, AccessMode::Write)?;
        Ok(self.world.get_mut::<T>(entity)?)
    }

    pub fn query<T: Component>(&mut self) -> Result<Query<'_, T>, SystemError> {
        self.access
            .require::<T>(AccessKind::Component, AccessMode::Read)?;
        Ok(self.world.query())
    }

    /// Applies repeated writes in order, preserving earlier changes on the first failure.
    pub fn try_update<T: Component, V, E: From<SystemError>>(
        &mut self,
        query: &mut WriteQuery<T>,
        updates: impl IntoIterator<Item = (EntityId, V)>,
        mut apply: impl FnMut(&mut T, V) -> Result<(), E>,
    ) -> Result<(), E> {
        self.access
            .require::<T>(AccessKind::Component, AccessMode::Write)?;
        self.world.with_write_view(query, |mut view| {
            for (id, value) in updates {
                apply(view.get_mut(id).map_err(SystemError::from)?, value)?;
            }
            Ok(())
        })
    }

    pub fn query_pair<A: Component, B: Component>(
        &mut self,
    ) -> Result<PairQuery<'_, A, B>, SystemError> {
        self.access
            .require::<A>(AccessKind::Component, AccessMode::Read)?;
        self.access
            .require::<B>(AccessKind::Component, AccessMode::Read)?;
        Ok(self.world.query_pair())
    }

    pub fn for_each_mut<T: Component>(
        &mut self,
        visit: impl FnMut(EntityId, &mut T),
    ) -> Result<(), SystemError> {
        self.access
            .require::<T>(AccessKind::Component, AccessMode::Write)?;
        self.world.for_each_mut(visit);
        Ok(())
    }

    pub fn for_each_read_write<R: Component, W: Component>(
        &mut self,
        visit: impl FnMut(EntityId, &R, &mut W),
    ) -> Result<(), SystemError> {
        self.access
            .require::<R>(AccessKind::Component, AccessMode::Read)?;
        self.access
            .require::<W>(AccessKind::Component, AccessMode::Write)?;
        Ok(self.world.for_each_read_write(visit)?)
    }
}

pub struct ResourceAccess<'a> {
    resources: &'a SharedResources<'a>,
    access: &'a Access,
}

impl ResourceAccess<'_> {
    pub fn with_write_pair<A: Component, B: Component, R>(
        &mut self,
        visit: impl FnOnce(&mut A, &mut B) -> R,
    ) -> Result<R, SystemError> {
        self.access
            .require::<A>(AccessKind::Resource, AccessMode::Write)?;
        self.access
            .require::<B>(AccessKind::Resource, AccessMode::Write)?;
        if TypeId::of::<A>() == TypeId::of::<B>() {
            return Err(AliasedQuery {
                component: type_name::<A>(),
            }
            .into());
        }
        let world = &self.resources.world;
        let id = self.resources.entity;
        let mut a = world
            .get_mut::<A>(id)
            .map_err(|_| SystemError::MissingResource(type_name::<A>()))?;
        let mut b = world
            .get_mut::<B>(id)
            .map_err(|_| SystemError::MissingResource(type_name::<B>()))?;
        Ok(visit(&mut a, &mut b))
    }

    pub fn with_read_write<R: Component, W: Component, T>(
        &mut self,
        visit: impl FnOnce(&R, &mut W) -> T,
    ) -> Result<T, SystemError> {
        self.access
            .require::<R>(AccessKind::Resource, AccessMode::Read)?;
        self.access
            .require::<W>(AccessKind::Resource, AccessMode::Write)?;
        if TypeId::of::<R>() == TypeId::of::<W>() {
            return Err(AliasedQuery {
                component: type_name::<R>(),
            }
            .into());
        }
        let world = &self.resources.world;
        let id = self.resources.entity;
        let read = world
            .get::<R>(id)
            .map_err(|_| SystemError::MissingResource(type_name::<R>()))?;
        let mut write = world
            .get_mut::<W>(id)
            .map_err(|_| SystemError::MissingResource(type_name::<W>()))?;
        Ok(visit(&read, &mut write))
    }

    pub fn get<T: Component>(&mut self) -> Result<impl Deref<Target = T> + '_, SystemError> {
        self.access
            .require::<T>(AccessKind::Resource, AccessMode::Read)?;
        self.resources
            .world
            .get::<T>(self.resources.entity)
            .map_err(|_| SystemError::MissingResource(type_name::<T>()))
    }

    pub fn get_mut<T: Component>(&mut self) -> Result<impl DerefMut<Target = T> + '_, SystemError> {
        self.access
            .require::<T>(AccessKind::Resource, AccessMode::Write)?;
        self.resources
            .world
            .get_mut::<T>(self.resources.entity)
            .map_err(|_| SystemError::MissingResource(type_name::<T>()))
    }
}
