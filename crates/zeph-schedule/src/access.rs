use std::any::{TypeId, type_name};

use zeph_ecs::Component;

use crate::SystemError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessKind {
    Component,
    Resource,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessMode {
    Read,
    Write,
}

#[derive(Clone, Copy)]
struct Entry {
    kind: AccessKind,
    mode: AccessMode,
    type_id: TypeId,
}

impl Entry {
    fn same_data(self, other: Self) -> bool {
        self.kind == other.kind && self.type_id == other.type_id
    }
}

/// A system declares writes for every value it can change, including through interior mutability.
#[derive(Clone, Default)]
pub struct Access(Vec<Entry>);

impl Access {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read<T: Component>(self) -> Self {
        self.with::<T>(AccessKind::Component, AccessMode::Read)
    }

    pub fn write<T: Component>(self) -> Self {
        self.with::<T>(AccessKind::Component, AccessMode::Write)
    }

    pub fn read_resource<T: Component>(self) -> Self {
        self.with::<T>(AccessKind::Resource, AccessMode::Read)
    }

    pub fn write_resource<T: Component>(self) -> Self {
        self.with::<T>(AccessKind::Resource, AccessMode::Write)
    }

    fn with<T: Component>(mut self, kind: AccessKind, mode: AccessMode) -> Self {
        let next = Entry {
            kind,
            mode,
            type_id: TypeId::of::<T>(),
        };
        match self.0.iter_mut().find(|entry| entry.same_data(next)) {
            Some(entry) if mode == AccessMode::Write => entry.mode = mode,
            Some(_) => {}
            None => self.0.push(next),
        }
        self
    }

    pub(crate) fn conflicts(&self, other: &Self) -> bool {
        self.0.iter().any(|a| {
            other.0.iter().any(|b| {
                a.same_data(*b) && (a.mode == AccessMode::Write || b.mode == AccessMode::Write)
            })
        })
    }

    pub(crate) fn require<T: Component>(
        &self,
        kind: AccessKind,
        mode: AccessMode,
    ) -> Result<(), SystemError> {
        let required = Entry {
            kind,
            mode,
            type_id: TypeId::of::<T>(),
        };
        if self.0.iter().any(|entry| {
            entry.same_data(required) && (entry.mode == AccessMode::Write || entry.mode == mode)
        }) {
            Ok(())
        } else {
            Err(SystemError::Undeclared {
                kind,
                mode,
                type_name: type_name::<T>(),
            })
        }
    }
}
