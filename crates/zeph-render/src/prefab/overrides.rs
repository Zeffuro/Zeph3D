use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    Entity, EntityTransform, EntityVisual,
    components::{ComponentRecord, MAX_COMPONENTS, validate_id as validate_component_id},
};

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct EntityOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// An absent field inherits the source visual. An explicit null clears it.
    #[serde(
        deserialize_with = "present_visual",
        skip_serializing_if = "Option::is_none"
    )]
    pub visual: Option<Option<EntityVisual>>,
    #[serde(skip_serializing_if = "TransformOverride::is_empty")]
    pub transform: TransformOverride,
    #[serde(
        deserialize_with = "crate::recipe::deserialize_unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub components: BTreeMap<String, Option<ComponentRecord>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TransformOverride {
    #[serde(skip_serializing_if = "axes_are_empty")]
    pub translation: [Option<f32>; 3],
    #[serde(skip_serializing_if = "axes_are_empty")]
    pub rotation_degrees: [Option<f32>; 3],
    #[serde(skip_serializing_if = "axes_are_empty")]
    pub scale: [Option<f32>; 3],
}

impl PartialEq for TransformOverride {
    fn eq(&self, other: &Self) -> bool {
        same_override_axes(self.translation, other.translation)
            && same_override_axes(self.rotation_degrees, other.rotation_degrees)
            && same_override_axes(self.scale, other.scale)
    }
}

impl EntityOverride {
    pub(crate) fn remap_entity_references(
        &mut self,
        remap: impl Fn(&str) -> Option<String>,
    ) -> Result<()> {
        for record in self.components.values_mut().flatten() {
            record.remap_entity_references(&remap)?;
        }
        Ok(())
    }

    pub(crate) fn clear_fields_from(&mut self, applied: &Self) {
        if applied.name.is_some() {
            self.name = None;
        }
        if applied.visual.is_some() {
            self.visual = None;
        }
        for component in applied.components.keys() {
            self.components.remove(component);
        }
        for (fields, promoted) in [
            (
                &mut self.transform.translation,
                &applied.transform.translation,
            ),
            (
                &mut self.transform.rotation_degrees,
                &applied.transform.rotation_degrees,
            ),
            (&mut self.transform.scale, &applied.transform.scale),
        ] {
            for (field, promoted) in fields.iter_mut().zip(promoted) {
                if promoted.is_some() {
                    *field = None;
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.visual.is_none()
            && self.transform.is_empty()
            && self.components.is_empty()
    }

    pub(crate) fn apply_to(&self, entity: &mut Entity) -> Result<()> {
        ensure!(
            self.components.len() <= MAX_COMPONENTS * 2,
            "too many component overrides"
        );
        for (id, value) in &self.components {
            validate_component_id(id)?;
            ensure!(
                value.as_ref().is_none_or(|value| value.id() == id),
                "component override {id:?} has a different type ID"
            );
            entity.components.replace(id, value.clone());
        }
        if let Some(name) = &self.name {
            entity.name.clone_from(name);
        }
        if let Some(visual) = &self.visual {
            entity.visual.clone_from(visual);
        }
        self.transform.apply_to(&mut entity.transform);
        entity.components.validate()
    }

    pub(super) fn record_changes(&mut self, base: &Entity, before: &Entity, after: &Entity) {
        if before.name != after.name {
            self.name = (base.name != after.name).then(|| after.name.clone());
        }
        if before.visual != after.visual {
            self.visual = (base.visual != after.visual).then(|| after.visual.clone());
        }
        self.transform
            .record_changes(base.transform, before.transform, after.transform);
        let added = after
            .components
            .iter()
            .filter(|record| before.components.get(record.id()).is_none());
        for record in before.components.iter().chain(added) {
            let id = record.id();
            let current = after.components.get(id);
            if before.components.get(id) != current {
                if base.components.get(id) == current {
                    self.components.remove(id);
                } else {
                    self.components.insert(id.to_owned(), current.cloned());
                }
            }
        }
    }
}

impl TransformOverride {
    pub fn is_empty(&self) -> bool {
        axes_are_empty(&self.translation)
            && axes_are_empty(&self.rotation_degrees)
            && axes_are_empty(&self.scale)
    }

    fn apply_to(&self, transform: &mut EntityTransform) {
        apply_axes(&mut transform.translation, self.translation);
        apply_axes(&mut transform.rotation_degrees, self.rotation_degrees);
        apply_axes(&mut transform.scale, self.scale);
    }

    fn record_changes(
        &mut self,
        base: EntityTransform,
        before: EntityTransform,
        after: EntityTransform,
    ) {
        record_axes(
            &mut self.translation,
            base.translation,
            before.translation,
            after.translation,
        );
        record_axes(
            &mut self.rotation_degrees,
            base.rotation_degrees,
            before.rotation_degrees,
            after.rotation_degrees,
        );
        record_axes(&mut self.scale, base.scale, before.scale, after.scale);
    }
}

fn present_visual<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<EntityVisual>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

fn axes_are_empty(axes: &[Option<f32>; 3]) -> bool {
    axes.iter().all(Option::is_none)
}

fn apply_axes(values: &mut [f32; 3], overrides: [Option<f32>; 3]) {
    for (value, patch) in values.iter_mut().zip(overrides) {
        if let Some(patch) = patch {
            *value = patch;
        }
    }
}

fn record_axes(
    overrides: &mut [Option<f32>; 3],
    base: [f32; 3],
    before: [f32; 3],
    after: [f32; 3],
) {
    for axis in 0..3 {
        let next = after[axis].to_bits();
        if before[axis].to_bits() != next {
            overrides[axis] = (base[axis].to_bits() != next).then_some(after[axis]);
        }
    }
}

pub(super) fn same_entity(a: &Entity, b: &Entity) -> bool {
    a == b
        && same_axes(a.transform.translation, b.transform.translation)
        && same_axes(a.transform.rotation_degrees, b.transform.rotation_degrees)
        && same_axes(a.transform.scale, b.transform.scale)
}

fn same_axes(a: [f32; 3], b: [f32; 3]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

fn same_override_axes(a: [Option<f32>; 3], b: [Option<f32>; 3]) -> bool {
    a == b && a.map(|axis| axis.map(f32::to_bits)) == b.map(|axis| axis.map(f32::to_bits))
}
