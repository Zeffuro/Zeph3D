use anyhow::{Context, Result, ensure};
use glam::Vec2;
use serde_json::{Map, Value};

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent,
};

pub const CHARACTER_BODY_2D_ID: &str = "zeph/character-body-2d";
pub const RIGID_BODY_2D_ID: &str = "zeph/rigid-body-2d";
pub const BOX_COLLIDER_2D_ID: &str = "zeph/box-collider-2d";
pub const CIRCLE_COLLIDER_2D_ID: &str = "zeph/circle-collider-2d";
pub const TOP_DOWN_MOVEMENT_ID: &str = "zeph/top-down-movement";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterBody2d {
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigidBody2d {
    pub gravity_scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColliderShape2d {
    Box { width: f32, height: f32 },
    Circle { radius: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Collider2d {
    pub shape: ColliderShape2d,
    pub offset: Vec2,
    pub sensor: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TopDownMovement {
    pub speed: f32,
}

const ENABLED: ComponentField = ComponentField {
    id: "enabled",
    label: "Enabled",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(true),
};

const SENSOR: ComponentField = ComponentField {
    id: "sensor",
    label: "Sensor",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(false),
};

const fn distance(id: &'static str, label: &'static str, min: f32, default: f32) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number {
            min,
            max: 100_000.0,
            units: "scene units",
        },
        default: ComponentValue::Number(default),
    }
}

const OFFSET_X: ComponentField = distance("offset_x", "Offset X", -100_000.0, 0.0);
const OFFSET_Y: ComponentField = distance("offset_y", "Offset Y", -100_000.0, 0.0);
const SPEED: ComponentField = ComponentField {
    id: "speed",
    label: "Speed",
    kind: ComponentFieldKind::Number {
        min: 0.0,
        max: 10_000.0,
        units: "scene units/s",
    },
    default: ComponentValue::Number(4.0),
};

const BODY_FIELDS: [ComponentField; 1] = [ENABLED];
const RIGID_BODY_FIELDS: [ComponentField; 1] = [ComponentField {
    id: "gravity_scale",
    label: "Gravity Scale",
    kind: ComponentFieldKind::Number {
        min: -100.0,
        max: 100.0,
        units: "",
    },
    default: ComponentValue::Number(1.0),
}];
const BOX_FIELDS: [ComponentField; 5] = [
    distance("width", "Width", 0.001, 1.0),
    distance("height", "Height", 0.001, 1.0),
    OFFSET_X,
    OFFSET_Y,
    SENSOR,
];
const CIRCLE_FIELDS: [ComponentField; 4] = [
    distance("radius", "Radius", 0.001, 0.5),
    OFFSET_X,
    OFFSET_Y,
    SENSOR,
];
const MOVEMENT_FIELDS: [ComponentField; 1] = [SPEED];

pub(super) const CHARACTER_BODY: ComponentDescriptor = ComponentDescriptor {
    id: CHARACTER_BODY_2D_ID,
    version: 1,
    label: "Character Body 2D",
    fields: &BODY_FIELDS,
    decode: decode_body,
    migrate_from: None,
};

pub(super) const BOX_COLLIDER: ComponentDescriptor = ComponentDescriptor {
    id: BOX_COLLIDER_2D_ID,
    version: 1,
    label: "Box Collider 2D",
    fields: &BOX_FIELDS,
    decode: decode_box,
    migrate_from: None,
};

pub(super) const RIGID_BODY: ComponentDescriptor = ComponentDescriptor {
    id: RIGID_BODY_2D_ID,
    version: 1,
    label: "Rigid Body 2D",
    fields: &RIGID_BODY_FIELDS,
    decode: decode_rigid_body,
    migrate_from: None,
};

pub(super) const CIRCLE_COLLIDER: ComponentDescriptor = ComponentDescriptor {
    id: CIRCLE_COLLIDER_2D_ID,
    version: 1,
    label: "Circle Collider 2D",
    fields: &CIRCLE_FIELDS,
    decode: decode_circle,
    migrate_from: None,
};

pub(super) const TOP_DOWN_MOVEMENT: ComponentDescriptor = ComponentDescriptor {
    id: TOP_DOWN_MOVEMENT_ID,
    version: 1,
    label: "Top-Down Movement",
    fields: &MOVEMENT_FIELDS,
    decode: decode_movement,
    migrate_from: None,
};

fn decode_fields<const N: usize>(
    fields: &Map<String, Value>,
    schema: &[ComponentField; N],
) -> Result<[ComponentValue; N]> {
    let mut values = std::array::from_fn(|index| schema[index].default.clone());
    for (id, value) in fields {
        let index = schema
            .iter()
            .position(|field| field.id == id)
            .with_context(|| format!("unknown field {id:?}"))?;
        values[index] = schema[index].decode(value)?;
    }
    Ok(values)
}

fn decode_body(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let [ComponentValue::Bool(enabled)] = decode_fields(fields, &BODY_FIELDS)? else {
        unreachable!("invalid Character Body 2D schema");
    };
    Ok(DecodedComponent::CharacterBody2d(CharacterBody2d {
        enabled,
    }))
}

fn decode_box(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let [
        ComponentValue::Number(width),
        ComponentValue::Number(height),
        ComponentValue::Number(x),
        ComponentValue::Number(y),
        ComponentValue::Bool(sensor),
    ] = decode_fields(fields, &BOX_FIELDS)?
    else {
        unreachable!("invalid Box Collider 2D schema");
    };
    Ok(DecodedComponent::Collider2d(Collider2d {
        shape: ColliderShape2d::Box { width, height },
        offset: Vec2::new(x, y),
        sensor,
    }))
}

fn decode_rigid_body(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let [ComponentValue::Number(gravity_scale)] = decode_fields(fields, &RIGID_BODY_FIELDS)? else {
        unreachable!("invalid Rigid Body 2D schema");
    };
    Ok(DecodedComponent::RigidBody2d(RigidBody2d { gravity_scale }))
}

fn decode_circle(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let [
        ComponentValue::Number(radius),
        ComponentValue::Number(x),
        ComponentValue::Number(y),
        ComponentValue::Bool(sensor),
    ] = decode_fields(fields, &CIRCLE_FIELDS)?
    else {
        unreachable!("invalid Circle Collider 2D schema");
    };
    Ok(DecodedComponent::Collider2d(Collider2d {
        shape: ColliderShape2d::Circle { radius },
        offset: Vec2::new(x, y),
        sensor,
    }))
}

fn decode_movement(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let [ComponentValue::Number(speed)] = decode_fields(fields, &MOVEMENT_FIELDS)? else {
        unreachable!("invalid Top-Down Movement schema");
    };
    Ok(DecodedComponent::TopDownMovement(TopDownMovement { speed }))
}

impl ComponentSet {
    pub fn rigid_body_2d(&self) -> Option<RigidBody2d> {
        match self.get(RIGID_BODY_2D_ID)?.decoded {
            DecodedComponent::RigidBody2d(body) => Some(body),
            _ => None,
        }
    }

    pub fn rigid_body_2d_conflicts(&self, id: &str) -> bool {
        match id {
            RIGID_BODY_2D_ID => {
                self.get(CHARACTER_BODY_2D_ID).is_some() || self.get(TOP_DOWN_MOVEMENT_ID).is_some()
            }
            CHARACTER_BODY_2D_ID | TOP_DOWN_MOVEMENT_ID => self.get(RIGID_BODY_2D_ID).is_some(),
            _ => false,
        }
    }
    pub fn character_body_2d(&self) -> Option<CharacterBody2d> {
        match self.get(CHARACTER_BODY_2D_ID)?.decoded {
            DecodedComponent::CharacterBody2d(body) => Some(body),
            _ => None,
        }
    }

    pub fn collider_2d(&self) -> Option<Collider2d> {
        self.iter().find_map(|record| match record.decoded {
            DecodedComponent::Collider2d(collider) => Some(collider),
            _ => None,
        })
    }

    pub fn top_down_movement(&self) -> Option<TopDownMovement> {
        match self.get(TOP_DOWN_MOVEMENT_ID)?.decoded {
            DecodedComponent::TopDownMovement(movement) => Some(movement),
            _ => None,
        }
    }

    pub fn collider_2d_conflicts(&self, id: &str) -> bool {
        let other = match id {
            BOX_COLLIDER_2D_ID => CIRCLE_COLLIDER_2D_ID,
            CIRCLE_COLLIDER_2D_ID => BOX_COLLIDER_2D_ID,
            _ => return false,
        };
        self.get(other).is_some()
    }

    pub(super) fn validate_collider_2d(&self, id: &str) -> Result<()> {
        ensure!(
            !self.collider_2d_conflicts(id),
            "an entity may have only one Box Collider 2D or Circle Collider 2D"
        );
        Ok(())
    }
}
