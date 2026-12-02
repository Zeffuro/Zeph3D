use anyhow::{Result, ensure};
use std::collections::BTreeSet;
use zeph_gameplay::properties::{
    PropertyValue,
    references::{NativeField, NativeKind},
};

use super::{ComponentDescriptor, ComponentField, ComponentFieldKind, GameComponent};

pub struct GameScriptField<T> {
    pub(super) descriptor: &'static ComponentField,
    access: FieldAccess<T>,
}

enum FieldAccess<T> {
    Bool(fn(&T, [f32; 3]) -> bool, Option<fn(&mut T, bool)>),
    Number(fn(&T, [f32; 3]) -> f32, Option<fn(&mut T, f32)>),
}

impl<T> GameScriptField<T> {
    pub const fn boolean(
        descriptor: &'static ComponentField,
        read: fn(&T, [f32; 3]) -> bool,
        write: Option<fn(&mut T, bool)>,
    ) -> Self {
        Self {
            descriptor,
            access: FieldAccess::Bool(read, write),
        }
    }

    pub const fn number(
        descriptor: &'static ComponentField,
        read: fn(&T, [f32; 3]) -> f32,
        write: Option<fn(&mut T, f32)>,
    ) -> Self {
        Self {
            descriptor,
            access: FieldAccess::Number(read, write),
        }
    }

    fn info(&self, component: &'static str) -> Option<NativeField> {
        let (kind, writable) = match (&self.access, self.descriptor.kind) {
            (FieldAccess::Bool(_, write), ComponentFieldKind::Bool) => {
                (NativeKind::Bool, write.is_some())
            }
            (FieldAccess::Number(_, write), ComponentFieldKind::Number { min, max, .. }) => {
                (NativeKind::Number { min, max }, write.is_some())
            }
            _ => return None,
        };
        Some(NativeField {
            component,
            id: self.descriptor.id,
            kind,
            writable,
        })
    }

    pub(super) fn read(&self, component: &T, translation: [f32; 3]) -> PropertyValue {
        match self.access {
            FieldAccess::Bool(read, _) => PropertyValue::Bool(read(component, translation)),
            FieldAccess::Number(read, _) => PropertyValue::Number(read(component, translation)),
        }
    }
}

pub(super) fn validate<T: GameComponent>(schema: &ComponentDescriptor) -> Result<()> {
    let mut ids = BTreeSet::new();
    for member in T::SCRIPT_FIELDS {
        let field = member.descriptor;
        super::validate_field(field, &mut ids)?;
        let info = member
            .info(schema.id)
            .ok_or_else(|| anyhow::anyhow!("wrong script accessor type for {}", field.id))?;
        if let Some(authored) = schema.fields.iter().find(|f| f.id == field.id) {
            ensure!(
                authored.kind == field.kind && authored.default == field.default,
                "script and authored descriptors disagree for {}",
                field.id
            );
        } else {
            ensure!(
                !info.writable,
                "computed component field {} must be read-only",
                field.id
            );
        }
    }
    Ok(())
}

pub(super) fn descriptors<T: GameComponent>()
-> impl Iterator<Item = (&'static ComponentField, NativeField)> {
    let id = T::SCHEMAS.last().expect("registered schema").id;
    T::SCRIPT_FIELDS.iter().map(move |member| {
        (
            member.descriptor,
            member.info(id).expect("validated script accessor"),
        )
    })
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(super) struct Adapter<T>(std::marker::PhantomData<T>);

#[cfg(any(feature = "luau", feature = "wasm"))]
impl<T: GameComponent> zeph_scene::NativeScriptFields for Adapter<T> {
    type Component = T;

    fn fields() -> impl Iterator<Item = NativeField> {
        descriptors::<T>().map(|(_, field)| field)
    }

    fn read(value: &T, member: usize, translation: [f32; 3]) -> PropertyValue {
        T::SCRIPT_FIELDS[member].read(value, translation)
    }

    fn write(value: &mut T, member: usize, new_value: PropertyValue) {
        match (&T::SCRIPT_FIELDS[member].access, new_value) {
            (FieldAccess::Bool(_, Some(write)), PropertyValue::Bool(v)) => write(value, v),
            (FieldAccess::Number(_, Some(write)), PropertyValue::Number(v)) => write(value, v),
            _ => unreachable!("checked script assignment"),
        }
    }
}
