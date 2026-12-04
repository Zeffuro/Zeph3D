use std::collections::HashMap;

use super::{
    ANIMATION_COMPONENT_ID, ANIMATION_STATE_FIELD, AnimationInputValue, EntityAnimationProperties,
    EntityProperties, PropertyKey, PropertyValue,
};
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
    animation: Option<AnimationEntry>,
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

impl NativeField {
    pub fn validate_write(self, value: PropertyValue) -> Result<(), &'static str> {
        if !self.writable {
            return Err("referenced component field is read-only");
        }
        match (self.kind, value) {
            (NativeKind::Bool, PropertyValue::Bool(_)) => Ok(()),
            (NativeKind::Number { min, max }, PropertyValue::Number(n))
                if (min..=max).contains(&n) =>
            {
                Ok(())
            }
            (NativeKind::Vector3, PropertyValue::Vector3(v))
                if v.into_iter().all(f32::is_finite) =>
            {
                Ok(())
            }
            _ => Err("invalid value for native component field"),
        }
    }
}

struct NativeEntry {
    field: NativeField,
    before: Option<PropertyValue>,
    pending: Option<PropertyValue>,
}

struct AnimationEntry {
    before: EntityAnimationProperties,
    pending: Vec<Option<AnimationInputValue>>,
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

    pub fn snapshot_animation(&mut self, slot: usize, value: Option<&EntityAnimationProperties>) {
        let entry = &mut self.values[slot].animation;
        if let Some(value) = value {
            let animation = entry.get_or_insert_with(|| AnimationEntry {
                before: value.clone(),
                pending: vec![None; value.input_count()],
            });
            animation.before.refresh(value);
            animation.pending.resize(value.input_count(), None);
            animation.pending.fill(None);
        } else {
            *entry = None;
        }
    }

    pub fn has_native_component(&self, slot: usize, component: &str) -> bool {
        self.values.get(slot).is_some_and(|entry| {
            if component == ANIMATION_COMPONENT_ID {
                entry.animation.is_some()
            } else {
                entry
                    .native
                    .iter()
                    .any(|e| e.field.component == component && e.before.is_some())
            }
        })
    }

    pub fn native_field(&self, slot: usize, component: &str, field: &str) -> Option<usize> {
        let entry = self.values.get(slot)?;
        if component == ANIMATION_COMPONENT_ID {
            let animation = entry.animation.as_ref()?;
            return if field == ANIMATION_STATE_FIELD {
                Some(entry.native.len())
            } else {
                Some(entry.native.len() + 1 + animation.before.input_index(field)?)
            };
        }
        entry.native.iter().position(|e| {
            e.field.component == component && e.field.id == field && e.before.is_some()
        })
    }

    pub fn native_get(&self, slot: usize, field: usize) -> Option<PropertyValue> {
        let entry = self.values.get(slot)?;
        if let Some(native) = entry.native.get(field) {
            return native.pending.or(native.before);
        }
        let animation = entry.animation.as_ref()?;
        let index = field.checked_sub(entry.native.len() + 1)?;
        let value =
            (*animation.pending.get(index)?).or_else(|| animation.before.input_at(index))?;
        Some(value.property())
    }

    pub fn native_text(&self, slot: usize, field: usize) -> Option<&str> {
        let entry = self.values.get(slot)?;
        (field == entry.native.len()).then_some(entry.animation.as_ref()?.before.state.as_ref())
    }

    pub fn native_set(
        &mut self,
        slot: usize,
        field: usize,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        let target = self
            .values
            .get_mut(slot)
            .ok_or("referenced component field is unavailable")?;
        if let Some(index) = field.checked_sub(target.native.len()) {
            let animation = target
                .animation
                .as_mut()
                .ok_or("referenced component field is unavailable")?;
            let index = index
                .checked_sub(1)
                .ok_or("referenced component field is read-only")?;
            let before = animation
                .before
                .input_at(index)
                .ok_or("referenced component field is unavailable")?;
            let next = before.apply(value)?;
            animation.pending[index] = (next != before).then_some(next);
            return Ok(());
        }
        let entry = target
            .native
            .get_mut(field)
            .filter(|e| e.before.is_some())
            .ok_or("referenced component field is unavailable")?;
        entry.field.validate_write(value)?;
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

    pub fn animation_changes(
        &self,
    ) -> impl Iterator<Item = (usize, usize, AnimationInputValue)> + '_ {
        self.values.iter().enumerate().flat_map(|(slot, entry)| {
            entry
                .animation
                .iter()
                .flat_map(|animation| &animation.pending)
                .enumerate()
                .filter_map(move |(index, value)| value.map(|value| (slot, index, value)))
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
            if let Some(animation) = &mut entry.animation {
                animation.pending.fill(None);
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
    use std::collections::BTreeMap;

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

    #[test]
    fn animation_fields_keep_native_lanes_stable_and_discard_failed_writes() {
        let mut frame = ReferenceFrame::default();
        frame.values.push(Entry::default());
        frame.configure_native(
            0,
            [NativeField {
                component: "test/sensor",
                id: "reading",
                kind: NativeKind::Bool,
                writable: true,
            }],
        );
        frame.snapshot_native(0, 0, Some(PropertyValue::Bool(true)));
        let instance = EntityAnimationProperties::new(
            "Éveil".into(),
            &BTreeMap::from([
                ("armed".into(), AnimationInputValue::Toggle(false)),
                ("power".into(), AnimationInputValue::Number(0.0)),
            ]),
        );
        frame.snapshot_animation(0, Some(&instance));
        let lane = |frame: &ReferenceFrame, name| {
            frame.native_field(0, ANIMATION_COMPONENT_ID, name).unwrap()
        };
        let (state, armed, power) = (
            lane(&frame, "state"),
            lane(&frame, "armed"),
            lane(&frame, "power"),
        );
        assert_eq!((state, armed, power), (1, 2, 3));
        assert_eq!(frame.native_get(0, 0), Some(PropertyValue::Bool(true)));
        assert_eq!(frame.native_text(0, state), Some("Éveil"));
        assert_eq!(frame.native_text(0, armed), None);
        assert!(
            frame
                .native_set(0, state, PropertyValue::Bool(false))
                .is_err()
        );
        assert!(
            frame
                .native_set(0, armed, PropertyValue::Number(1.0))
                .is_err()
        );
        assert!(
            frame
                .native_set(0, power, PropertyValue::Number(f32::NAN))
                .is_err()
        );
        frame
            .native_set(0, armed, PropertyValue::Bool(true))
            .unwrap();
        assert_eq!(frame.native_get(0, armed), Some(PropertyValue::Bool(true)));
        assert_eq!(
            frame.animation_changes().collect::<Vec<_>>(),
            [(0, 0, AnimationInputValue::Toggle(true))]
        );
        assert_eq!(frame.native_changes().count(), 0);
        frame.discard();
        assert_eq!(frame.native_get(0, armed), Some(PropertyValue::Bool(false)));
        frame.snapshot_animation(0, None);
        assert_eq!(frame.animation_changes().count(), 0);
        assert_eq!(frame.native_text(0, state), None);
        assert_eq!(frame.native_field(0, ANIMATION_COMPONENT_ID, "armed"), None);
        assert_eq!(frame.native_get(0, 0), Some(PropertyValue::Bool(true)));
    }
}
