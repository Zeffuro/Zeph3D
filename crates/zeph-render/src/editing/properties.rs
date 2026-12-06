use std::{
    collections::BTreeMap,
    ops::Bound::{self, Excluded, Unbounded},
};

use serde::{Deserialize, Serialize};

use super::EntityVisualFields;
use crate::{
    EntityTransform, EntityVisual, PrefabProperty,
    components::{ComponentFieldEdits, ComponentValue},
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "field", rename_all = "snake_case", deny_unknown_fields)]
pub enum EntityPropertyEdit {
    RevertPrefab {
        properties: Vec<PrefabProperty>,
    },
    Name {
        value: String,
    },
    Transform {
        property: EntityTransformField,
        axis: EntityAxis,
        value: f32,
    },
    TransformFields {
        #[serde(deserialize_with = "crate::recipe::deserialize_unique_map")]
        fields: BTreeMap<EntityTransformField, Option<[f32; 3]>>,
    },
    Visual {
        value: Option<EntityVisual>,
    },
    VisualFields {
        fields: EntityVisualFields,
    },
    AnimationStateMachine {
        value: Option<Box<crate::AnimationStateMachine>>,
    },
    ReplaceLocomotionWithAnimationStateMachine {
        value: Box<crate::AnimationStateMachine>,
    },
    AnimationGraphBinding {
        value: Option<Box<crate::AnimationGraphBinding>>,
    },
    BehaviorStateMachine {
        value: Option<Box<crate::BehaviorStateMachine>>,
    },
    BehaviorGraphBinding {
        value: Option<Box<crate::BehaviorGraphBinding>>,
    },
    SpriteAnimation {
        value: Option<Box<crate::SpriteAnimation>>,
    },
    ProjectShader {
        value: Option<Box<crate::project_shaders::Binding>>,
    },
    #[serde(rename = "box_trigger_3d")]
    BoxTrigger3d {
        value: Box<crate::components::BoxTrigger3d>,
    },
    #[serde(rename = "bone_trigger_3d")]
    BoneTrigger3d {
        value: Box<crate::components::BoneTrigger3d>,
    },
    ComponentPresence {
        component: String,
        present: bool,
    },
    Component {
        component: String,
        property: String,
        value: Option<ComponentValue>,
    },
    ComponentFields {
        component: String,
        #[serde(deserialize_with = "crate::recipe::deserialize_unique_map")]
        fields: ComponentFieldEdits,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum EntityTransformField {
    Translation,
    RotationDegrees,
    Scale,
}

impl EntityTransformField {
    pub const ALL: [Self; 3] = [Self::Translation, Self::RotationDegrees, Self::Scale];

    pub fn id(self) -> &'static str {
        match self {
            Self::Translation => "translation",
            Self::RotationDegrees => "rotation_degrees",
            Self::Scale => "scale",
        }
    }

    pub fn metadata(self) -> &'static TransformProperty {
        &ENTITY_TRANSFORM_PROPERTIES[self as usize]
    }

    pub fn values(self, transform: &EntityTransform) -> &[f32; 3] {
        match self {
            Self::Translation => &transform.translation,
            Self::RotationDegrees => &transform.rotation_degrees,
            Self::Scale => &transform.scale,
        }
    }

    pub fn values_mut(self, transform: &mut EntityTransform) -> &mut [f32; 3] {
        match self {
            Self::Translation => &mut transform.translation,
            Self::RotationDegrees => &mut transform.rotation_degrees,
            Self::Scale => &mut transform.scale,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum EntityAxis {
    X,
    Y,
    Z,
}

impl EntityAxis {
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyType {
    Float3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyUnits {
    SceneUnits,
    Degrees,
    Multiplier,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformProperty {
    pub id: &'static str,
    pub label: &'static str,
    pub value_type: PropertyType,
    pub units: PropertyUnits,
    /// Bounds for finite local components. Composed world transforms are validated separately.
    pub component_bounds: (Bound<f32>, Bound<f32>),
    pub editable: bool,
}

pub const ENTITY_TRANSFORM_PROPERTIES: [TransformProperty; 3] = [
    TransformProperty {
        id: "entity.transform.translation",
        label: "Translation",
        value_type: PropertyType::Float3,
        units: PropertyUnits::SceneUnits,
        component_bounds: (Unbounded, Unbounded),
        editable: true,
    },
    TransformProperty {
        id: "entity.transform.rotation_degrees",
        label: "Rotation",
        value_type: PropertyType::Float3,
        units: PropertyUnits::Degrees,
        component_bounds: (Unbounded, Unbounded),
        editable: true,
    },
    TransformProperty {
        id: "entity.transform.scale",
        label: "Scale",
        value_type: PropertyType::Float3,
        units: PropertyUnits::Multiplier,
        component_bounds: (Excluded(0.0), Unbounded),
        editable: true,
    },
];
