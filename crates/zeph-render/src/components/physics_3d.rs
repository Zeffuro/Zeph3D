use anyhow::{Context, Result, ensure};
use glam::{Mat3, Mat4};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Arc;
use zeph_asset::AssetId;
use zeph_physics::{MotorConfig3d, MotorShape3d};

use crate::{
    CollisionLayer, MAX_TRIGGER_CONNECTIONS, TriggerConnection, scene_physics::layer_mask,
};

use super::{
    AuthoredComponent, BOX_COLLIDER_2D_ID, CHARACTER_BODY_2D_ID, CIRCLE_COLLIDER_2D_ID,
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentRecord, ComponentSet,
    ComponentValue, DecodedComponent, RIGID_BODY_2D_ID, TOP_DOWN_MOVEMENT_ID,
};

pub const CHARACTER_MOTOR_3D_ID: &str = "zeph/character-motor-3d";
pub const BOX_COLLIDER_3D_ID: &str = "zeph/box-collider-3d";
pub const BOX_TRIGGER_3D_ID: &str = "zeph/box-trigger-3d";
pub const RIGID_BODY_3D_ID: &str = "zeph/rigid-body-3d";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterMotorSettings3d {
    pub motor: MotorConfig3d,
    pub feet_offset: f32,
    pub face_movement: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigidBody3d {
    pub gravity_scale: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BoxTrigger3d {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub membership: Option<Vec<AssetId>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub connections: Vec<TriggerConnection>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub scene_character_only: bool,
}

impl BoxTrigger3d {
    pub(crate) fn resolve_membership(&self, layers: &[CollisionLayer]) -> Result<u32> {
        layer_mask(self.membership.as_deref(), layers)
    }
}

const fn number(
    id: &'static str,
    label: &'static str,
    min: f32,
    max: f32,
    units: &'static str,
    default: f32,
) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number { min, max, units },
        default: ComponentValue::Number(default),
    }
}

const fn distance(id: &'static str, label: &'static str, min: f32, default: f32) -> ComponentField {
    number(id, label, min, 100_000.0, "scene units", default)
}

const MOTOR_FIELDS: [ComponentField; 16] = [
    ComponentField {
        id: "box",
        label: "Shape",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(false),
    },
    number("speed", "Speed", 0.0, 10_000.0, "scene units/s", 5.0),
    distance("radius", "Capsule radius", 0.001, 0.35),
    distance("width", "Width", 0.002, 0.7),
    distance("height", "Height", 0.002, 1.7),
    distance("depth", "Depth", 0.002, 0.7),
    distance("feet_offset", "Feet offset Y", -100_000.0, 0.0),
    number("gravity", "Gravity", 0.0, 10_000.0, "scene units/s²", 19.62),
    number(
        "max_slope_degrees",
        "Maximum slope",
        0.0,
        90.0_f32.next_down(),
        "degrees",
        45.0,
    ),
    distance("step_height", "Step height", 0.0, 0.32),
    distance("step_min_width", "Step clearance", 0.0, 0.2),
    distance("ground_snap", "Ground snap", 0.0, 0.18),
    distance("skin", "Skin", 0.00001, 0.02),
    ComponentField {
        id: "face_movement",
        label: "Face movement",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(false),
    },
    ComponentField {
        id: "jump_enabled",
        label: "Jump enabled",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(false),
    },
    number(
        "jump_speed",
        "Jump speed",
        0.0,
        10_000.0,
        "scene units/s",
        6.0,
    ),
];
const GRAVITY_SCALE: ComponentField =
    number("gravity_scale", "Gravity Scale", -100.0, 100.0, "", 1.0);

pub(super) const CHARACTER_MOTOR: ComponentDescriptor = ComponentDescriptor {
    id: CHARACTER_MOTOR_3D_ID,
    version: 1,
    label: "Character Motor 3D",
    fields: &MOTOR_FIELDS,
    decode: decode_motor,
    migrate_from: None,
};

pub(super) const BOX_COLLIDER: ComponentDescriptor = ComponentDescriptor {
    id: BOX_COLLIDER_3D_ID,
    version: 1,
    label: "Box Collider 3D",
    fields: &[],
    decode: decode_box,
    migrate_from: None,
};

pub(super) const RIGID_BODY: ComponentDescriptor = ComponentDescriptor {
    id: RIGID_BODY_3D_ID,
    version: 1,
    label: "Rigid Body 3D",
    fields: &[GRAVITY_SCALE],
    decode: decode_rigid_body,
    migrate_from: None,
};

pub(super) const BOX_TRIGGER: ComponentDescriptor = ComponentDescriptor {
    version: 2,
    decode: decode_trigger,
    ..BOX_TRIGGER_V1
};

pub(super) const BOX_TRIGGER_V1: ComponentDescriptor = ComponentDescriptor {
    id: BOX_TRIGGER_3D_ID,
    version: 1,
    label: "Box Trigger 3D",
    fields: &[],
    decode: decode_legacy_trigger,
    migrate_from: None,
};

fn decode_motor(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let mut values = MOTOR_FIELDS.map(|field| field.default);
    for (id, value) in fields {
        let index = MOTOR_FIELDS
            .iter()
            .position(|field| field.id == id)
            .with_context(|| format!("unknown field {id:?}"))?;
        values[index] = MOTOR_FIELDS[index].decode(value)?;
    }
    let [
        ComponentValue::Bool(box_shape),
        ComponentValue::Number(speed),
        ComponentValue::Number(radius),
        ComponentValue::Number(width),
        ComponentValue::Number(height),
        ComponentValue::Number(depth),
        ComponentValue::Number(feet_offset),
        ComponentValue::Number(gravity),
        ComponentValue::Number(slope),
        ComponentValue::Number(step_height),
        ComponentValue::Number(step_min_width),
        ComponentValue::Number(ground_snap),
        ComponentValue::Number(skin),
        ComponentValue::Bool(face_movement),
        ComponentValue::Bool(jump_enabled),
        ComponentValue::Number(jump_speed),
    ] = values
    else {
        unreachable!("invalid Character Motor 3D schema");
    };
    let shape = if box_shape {
        ensure!(
            [width, height, depth]
                .into_iter()
                .all(|dimension| dimension * 0.5 > skin),
            "box width, height and depth must each exceed twice the skin"
        );
        MotorShape3d::Box { width, depth }
    } else {
        ensure!(
            height >= radius * 2.0 && radius > skin,
            "capsule height must be at least twice the radius, and radius must exceed skin"
        );
        MotorShape3d::Capsule
    };
    let motor = MotorConfig3d {
        shape,
        radius,
        height,
        speed,
        jump_enabled,
        jump_speed,
        gravity,
        max_slope_angle: slope
            .to_radians()
            .min(std::f32::consts::FRAC_PI_2.next_down()),
        step_height,
        step_min_width,
        ground_snap,
        skin,
        ..MotorConfig3d::default()
    };
    motor.validate()?;
    Ok(DecodedComponent::CharacterMotor3d(
        CharacterMotorSettings3d {
            motor,
            feet_offset,
            face_movement,
        },
    ))
}

pub(super) fn motor_field_description(field: &str) -> Option<&'static str> {
    match field {
        "box" => Some(
            "Use a capsule or a box. A box stays upright and aligned to the world axes as the visual turns.",
        ),
        "width" => Some("Full box width along world X."),
        "height" => Some("Full height of the collision shape along world Y."),
        "depth" => Some("Full box depth along world Z."),
        "radius" => Some("Radius of the capsule. Used only for the Capsule shape."),
        "feet_offset" => {
            Some("World Y offset from the actor origin to the bottom of the collision shape.")
        }
        _ => None,
    }
}

fn decode_box(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    ensure!(
        fields.is_empty(),
        "Box Collider 3D uses the entity transform for its center, rotation and half extents"
    );
    Ok(DecodedComponent::BoxCollider3d)
}

fn decode_rigid_body(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let mut gravity_scale = GRAVITY_SCALE.default;
    for (id, value) in fields {
        ensure!(id == GRAVITY_SCALE.id, "unknown field {id:?}");
        gravity_scale = GRAVITY_SCALE.decode(value)?;
    }
    let ComponentValue::Number(gravity_scale) = gravity_scale else {
        unreachable!("invalid Rigid Body 3D schema");
    };
    Ok(DecodedComponent::RigidBody3d(RigidBody3d { gravity_scale }))
}

fn decode_legacy_trigger(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    ensure!(
        !fields.contains_key("scene_character_only"),
        "unknown field \"scene_character_only\""
    );
    decode_trigger(fields)
}

fn decode_trigger(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let trigger: BoxTrigger3d = serde_json::from_value(Value::Object(fields.clone()))?;
    ensure!(
        trigger.connections.len() <= MAX_TRIGGER_CONNECTIONS,
        "a trigger supports up to {MAX_TRIGGER_CONNECTIONS} connections"
    );
    Ok(DecodedComponent::BoxTrigger3d(Arc::new(trigger)))
}

pub(crate) fn rigid_body_parent_basis(parent: Mat4) -> Result<Mat3> {
    let basis = Mat3::from_mat4(parent);
    let basis = basis * basis.x_axis.length().recip();
    ensure!(
        (basis.transpose() * basis).abs_diff_eq(Mat3::IDENTITY, 2e-5),
        "Rigid Body 3D needs uniform parent world scale and no shear"
    );
    Ok(basis)
}

impl ComponentSet {
    pub fn character_motor_3d(&self) -> Option<CharacterMotorSettings3d> {
        match self.get(CHARACTER_MOTOR_3D_ID)?.decoded {
            DecodedComponent::CharacterMotor3d(settings) => Some(settings),
            _ => None,
        }
    }

    pub fn has_box_collider_3d(&self) -> bool {
        self.get(BOX_COLLIDER_3D_ID)
            .is_some_and(|record| record.decoded == DecodedComponent::BoxCollider3d)
    }

    pub fn box_trigger_3d(&self) -> Option<&BoxTrigger3d> {
        match &self.get(BOX_TRIGGER_3D_ID)?.decoded {
            DecodedComponent::BoxTrigger3d(trigger) => Some(trigger),
            _ => None,
        }
    }

    pub(crate) fn set_box_trigger_3d(&mut self, trigger: &BoxTrigger3d) -> Result<()> {
        let current = self
            .get(BOX_TRIGGER_3D_ID)
            .context("add Box Trigger 3D to this entity first")?;
        let DecodedComponent::BoxTrigger3d(value) = &current.decoded else {
            anyhow::bail!("add Box Trigger 3D to this entity first");
        };
        self.validate()?;
        if value.as_ref() == trigger {
            return Ok(());
        }
        let version = if trigger.scene_character_only {
            BOX_TRIGGER.version
        } else {
            current.version()
        };
        let Value::Object(fields) = serde_json::to_value(trigger)? else {
            unreachable!("Box Trigger 3D serializes to a struct")
        };
        let replacement = ComponentRecord::new(AuthoredComponent {
            id: BOX_TRIGGER_3D_ID.to_owned(),
            version,
            fields,
            required: current.required(),
        })?;
        self.replace(BOX_TRIGGER_3D_ID, Some(replacement));
        Ok(())
    }

    pub fn box_trigger_3d_conflict(&self, id: &str) -> Option<&'static str> {
        const EXCLUSIVE: [&str; 8] = [
            BOX_COLLIDER_3D_ID,
            CHARACTER_MOTOR_3D_ID,
            RIGID_BODY_3D_ID,
            BOX_COLLIDER_2D_ID,
            CIRCLE_COLLIDER_2D_ID,
            CHARACTER_BODY_2D_ID,
            RIGID_BODY_2D_ID,
            TOP_DOWN_MOVEMENT_ID,
        ];
        ((id == BOX_TRIGGER_3D_ID && EXCLUSIVE.iter().any(|other| self.get(other).is_some()))
            || (self.box_trigger_3d().is_some() && EXCLUSIVE.contains(&id)))
        .then_some("Use a separate entity for Box Trigger 3D and other physics components.")
    }

    pub fn rigid_body_3d(&self) -> Option<RigidBody3d> {
        match self.get(RIGID_BODY_3D_ID)?.decoded {
            DecodedComponent::RigidBody3d(body) => Some(body),
            _ => None,
        }
    }

    pub fn rigid_body_3d_conflict(&self, id: &str) -> Option<&'static str> {
        const XY: [&str; 5] = [
            CHARACTER_BODY_2D_ID,
            RIGID_BODY_2D_ID,
            BOX_COLLIDER_2D_ID,
            CIRCLE_COLLIDER_2D_ID,
            TOP_DOWN_MOVEMENT_ID,
        ];
        let adding_rigid = id == RIGID_BODY_3D_ID;
        let has_rigid = self.rigid_body_3d().is_some();
        if (adding_rigid && self.get(CHARACTER_MOTOR_3D_ID).is_some())
            || (id == CHARACTER_MOTOR_3D_ID && has_rigid)
        {
            Some("Rigid Body 3D and Character Motor 3D need separate entities.")
        } else if (adding_rigid && XY.into_iter().any(|id| self.get(id).is_some()))
            || (has_rigid && XY.contains(&id))
        {
            Some("Rigid Body 3D and 2D physics components need separate entities.")
        } else {
            None
        }
    }
}
