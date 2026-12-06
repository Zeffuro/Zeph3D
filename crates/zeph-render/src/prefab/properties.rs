use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    EntityScene,
    editing::{EntityAxis, EntityTransformField},
};

use super::{EntityOverride, PrefabLibrary, TransformOverride};

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PrefabProperty {
    Name,
    Visual,
    TransformAxis {
        property: EntityTransformField,
        axis: EntityAxis,
    },
    Component {
        component: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyOrigin {
    Authored,
    Inherited,
    Override,
}

#[derive(Clone, Copy)]
pub enum PrefabPropertyLayer<'a> {
    Authored,
    Linked(Option<&'a EntityOverride>),
}

impl<'a> PrefabPropertyLayer<'a> {
    pub fn origin(self, property: &PrefabProperty) -> PropertyOrigin {
        match self {
            Self::Authored => PropertyOrigin::Authored,
            Self::Linked(Some(overrides)) if overrides.contains(property) => {
                PropertyOrigin::Override
            }
            Self::Linked(_) => PropertyOrigin::Inherited,
        }
    }

    pub fn removed_components(self) -> impl Iterator<Item = &'a str> {
        match self {
            Self::Linked(overrides) => overrides,
            Self::Authored => None,
        }
        .into_iter()
        .flat_map(|overrides| &overrides.components)
        .filter_map(|(id, record)| record.is_none().then_some(id.as_str()))
    }
}

impl EntityScene {
    pub fn prefab_property_layer(&self, id: &str) -> PrefabPropertyLayer<'_> {
        let Some(member) = self.prefab_member(id) else {
            return PrefabPropertyLayer::Authored;
        };
        let overrides = self
            .prefab_instances
            .iter()
            .find(|instance| instance.anchor == member.anchor)
            .and_then(|instance| instance.overrides.get(&member.source));
        PrefabPropertyLayer::Linked(overrides)
    }

    pub fn prefab_property_layers<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Vec<PrefabPropertyLayer<'_>> {
        let instances: HashMap<_, _> = self
            .prefab_instances
            .iter()
            .map(|instance| (instance.anchor.as_str(), &instance.overrides))
            .collect();
        ids.into_iter()
            .map(|id| {
                self.prefab_member(id)
                    .map_or(PrefabPropertyLayer::Authored, |member| {
                        PrefabPropertyLayer::Linked(
                            instances
                                .get(member.anchor.as_str())
                                .and_then(|overrides| overrides.get(&member.source)),
                        )
                    })
            })
            .collect()
    }

    pub(crate) fn revert_prefab_properties(
        &mut self,
        library: &PrefabLibrary,
        entities: &[String],
        properties: &[PrefabProperty],
    ) -> Result<()> {
        ensure!(
            !properties.is_empty(),
            "select at least one prefab property to revert"
        );
        ensure!(
            properties.iter().collect::<HashSet<_>>().len() == properties.len(),
            "duplicate prefab property to revert"
        );
        ensure!(
            !entities.is_empty(),
            "select at least one linked prefab member"
        );
        let mut sources = BTreeMap::<_, HashSet<_>>::new();
        for id in entities {
            let member = self
                .prefab_member(id)
                .with_context(|| format!("Entity {id:?} is not a linked prefab member"))?;
            ensure!(
                sources
                    .entry(member.anchor.clone())
                    .or_default()
                    .insert(member.source.clone()),
                "duplicate entity {id:?} in prefab revert"
            );
        }
        let mut changed = false;
        for instance in &mut self.prefab_instances {
            let Some(paths) = sources.get(&instance.anchor) else {
                continue;
            };
            for path in paths {
                let Some(overrides) = instance.overrides.get_mut(path) else {
                    continue;
                };
                let mut cleared = false;
                for property in properties {
                    cleared |= overrides.clear(property);
                }
                if cleared && overrides.is_empty() {
                    instance.overrides.remove(path);
                }
                changed |= cleared;
            }
        }
        if changed {
            self.resolve_prefabs(library)?;
        }
        Ok(())
    }
}

impl EntityOverride {
    fn contains(&self, property: &PrefabProperty) -> bool {
        match property {
            PrefabProperty::Name => self.name.is_some(),
            PrefabProperty::Visual => self.visual.is_some(),
            PrefabProperty::TransformAxis { property, axis } => {
                self.transform.axes(*property)[axis.index()].is_some()
            }
            PrefabProperty::Component { component } => self.components.contains_key(component),
        }
    }

    fn clear(&mut self, property: &PrefabProperty) -> bool {
        match property {
            PrefabProperty::Name => self.name.take().is_some(),
            PrefabProperty::Visual => self.visual.take().is_some(),
            PrefabProperty::TransformAxis { property, axis } => self.transform.axes_mut(*property)
                [axis.index()]
            .take()
            .is_some(),
            PrefabProperty::Component { component } => self.components.remove(component).is_some(),
        }
    }
}

impl TransformOverride {
    fn axes(&self, property: EntityTransformField) -> &[Option<f32>; 3] {
        match property {
            EntityTransformField::Translation => &self.translation,
            EntityTransformField::RotationDegrees => &self.rotation_degrees,
            EntityTransformField::Scale => &self.scale,
        }
    }

    fn axes_mut(&mut self, property: EntityTransformField) -> &mut [Option<f32>; 3] {
        match property {
            EntityTransformField::Translation => &mut self.translation,
            EntityTransformField::RotationDegrees => &mut self.rotation_degrees,
            EntityTransformField::Scale => &mut self.scale,
        }
    }
}
