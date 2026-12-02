use std::collections::HashMap;

use super::{EntityProperties, PropertyKey, PropertyValue};
use crate::script_properties::{Instance, ValueRef};

#[derive(Default)]
pub struct ReferenceFrame {
    names: HashMap<String, usize>,
    targets: Vec<String>,
    values: Vec<Entry>,
}

#[derive(Default)]
struct Entry {
    before: Option<EntityProperties>,
    staged: Option<EntityProperties>,
    movable: bool,
    native: Vec<NativeEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NativeKind {
    Bool,
    Number { min: f32, max: f32 },
    Vector3,
}

#[derive(Clone, Copy, Debug)]
pub struct NativeField {
    pub component: &'static str,
    pub id: &'static str,
    pub kind: NativeKind,
    pub writable: bool,
}

struct NativeEntry {
    field: NativeField,
    before: Option<PropertyValue>,
    pending: Option<PropertyValue>,
}

impl ReferenceFrame {
    pub fn from_instance(instance: Option<&Instance>) -> Self {
        let mut frame = Self::default();
        if let Some(instance) = instance {
            for (name, value) in instance.fields() {
                if let ValueRef::Entity(Some(id)) = value {
                    let slot = frame
                        .targets
                        .iter()
                        .position(|target| target == id)
                        .unwrap_or_else(|| {
                            frame.targets.push(id.to_owned());
                            frame.values.push(Entry::default());
                            frame.targets.len() - 1
                        });
                    frame.names.insert(name.to_owned(), slot);
                }
            }
        }
        frame
    }

    pub fn target_ids(&self) -> &[String] {
        &self.targets
    }

    pub fn slot(&self, name: &str) -> Option<usize> {
        self.names.get(name).copied()
    }

    pub fn snapshot(&mut self, slot: usize, value: Option<EntityProperties>, movable: bool) {
        let entry = &mut self.values[slot];
        entry.before = value;
        entry.staged = value;
        entry.movable = movable;
    }

    pub fn configure_native(&mut self, slot: usize, fields: impl IntoIterator<Item = NativeField>) {
        self.values[slot].native = fields
            .into_iter()
            .map(|field| NativeEntry {
                field,
                before: None,
                pending: None,
            })
            .collect();
    }

    pub fn snapshot_native(&mut self, slot: usize, index: usize, value: Option<PropertyValue>) {
        let entry = &mut self.values[slot].native[index];
        entry.before = value;
        entry.pending = None;
    }

    pub fn has_native_component(&self, slot: usize, component: &str) -> bool {
        self.values.get(slot).is_some_and(|entry| {
            entry
                .native
                .iter()
                .any(|e| e.field.component == component && e.before.is_some())
        })
    }

    pub fn native_field(&self, slot: usize, component: &str, field: &str) -> Option<usize> {
        self.values.get(slot)?.native.iter().position(|e| {
            e.field.component == component && e.field.id == field && e.before.is_some()
        })
    }

    pub fn native_get(&self, slot: usize, field: usize) -> Option<PropertyValue> {
        let entry = self.values.get(slot)?.native.get(field)?;
        entry.pending.or(entry.before)
    }

    pub fn native_set(
        &mut self,
        slot: usize,
        field: usize,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        let entry = self
            .values
            .get_mut(slot)
            .and_then(|e| e.native.get_mut(field))
            .filter(|e| e.before.is_some())
            .ok_or("referenced component field is unavailable")?;
        if !entry.field.writable {
            return Err("referenced component field is read-only");
        }
        match (entry.field.kind, value) {
            (NativeKind::Bool, PropertyValue::Bool(_)) => {}
            (NativeKind::Number { min, max }, PropertyValue::Number(n))
                if (min..=max).contains(&n) => {}
            (NativeKind::Vector3, PropertyValue::Vector3(v))
                if v.into_iter().all(f32::is_finite) => {}
            _ => return Err("invalid value for native component field"),
        }
        entry.pending = (Some(value) != entry.before).then_some(value);
        Ok(())
    }

    pub fn native_changes(&self) -> impl Iterator<Item = (usize, usize, PropertyValue)> + '_ {
        self.values.iter().enumerate().flat_map(|(slot, entry)| {
            entry
                .native
                .iter()
                .enumerate()
                .filter_map(move |(index, e)| e.pending.map(|v| (slot, index, v)))
        })
    }

    pub fn changes(
        &self,
    ) -> impl Iterator<Item = (usize, EntityProperties, EntityProperties)> + '_ {
        self.values.iter().enumerate().filter_map(|(slot, entry)| {
            let (before, after) = entry.before.zip(entry.staged)?;
            (before != after).then_some((slot, before, after))
        })
    }

    pub fn discard(&mut self) {
        for entry in &mut self.values {
            entry.staged = entry.before;
            for e in &mut entry.native {
                e.pending = None;
            }
        }
    }

    pub fn get(&self, slot: usize, key: PropertyKey) -> Option<PropertyValue> {
        self.values.get(slot)?.staged?.get(key)
    }

    pub fn set(
        &mut self,
        slot: usize,
        key: PropertyKey,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        let entry = self
            .values
            .get_mut(slot)
            .ok_or("unknown entity reference")?;
        let properties = entry
            .staged
            .as_mut()
            .ok_or("referenced entity is unavailable")?;
        if !key.is_outline() && !entry.movable {
            return Err("the referenced transform is controlled by another system");
        }
        properties.set(key, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_nan_does_not_schedule_a_native_write() {
        let mut frame = ReferenceFrame::default();
        frame.values.push(Entry::default());
        frame.configure_native(
            0,
            [NativeField {
                component: "test/sensor",
                id: "reading",
                kind: NativeKind::Number { min: 0., max: 1. },
                writable: false,
            }],
        );
        frame.snapshot_native(0, 0, Some(PropertyValue::Number(f32::NAN)));
        assert_eq!(frame.native_changes().count(), 0);
    }
}
