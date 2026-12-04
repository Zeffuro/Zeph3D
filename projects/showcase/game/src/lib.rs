use anyhow::{Context, Result};
use glam::Vec3;
use serde_json::{Map, Value, json};
use zeph_render::components::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentRecord, ComponentValue,
    GameComponent, GameComponentRegistration, GameScriptField, register_game_components,
};
use zeph_scene::{FIXED_HZ, Pose, Runtime};
use zeph_schedule::{Access, SystemError};

mod countdown;

#[cfg(test)]
mod tests;

const PATROL_ID: &str = "showcase/patrol";
const ENABLED: ComponentField = ComponentField {
    id: "enabled",
    label: "Enabled",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(true),
};
const LEGACY_SPEED: ComponentField = speed_field(1.0);
const SPEED: ComponentField = speed_field(1.5);
const RANGE: ComponentField = ComponentField {
    id: "range",
    label: "Patrol Range",
    kind: ComponentFieldKind::Number {
        min: 0.1,
        max: 16.0,
        units: "scene units",
    },
    default: ComponentValue::Number(2.0),
};
static LEGACY_FIELDS: [ComponentField; 2] = [ENABLED, LEGACY_SPEED];
static CURRENT_FIELDS: [ComponentField; 3] = [ENABLED, SPEED, RANGE];
static DISTANCE: ComponentField = ComponentField {
    id: "distance",
    label: "Distance from start",
    kind: ComponentFieldKind::Number {
        min: -f32::MAX,
        max: f32::MAX,
        units: "scene units",
    },
    default: ComponentValue::Number(0.0),
};

const fn speed_field(default: f32) -> ComponentField {
    ComponentField {
        id: "speed",
        label: "Travel Speed",
        kind: ComponentFieldKind::Number {
            min: 0.0,
            max: 12.0,
            units: "scene units/s",
        },
        default: ComponentValue::Number(default),
    }
}

static REGISTRATIONS: [GameComponentRegistration; 2] = [
    GameComponentRegistration::of::<Patrol>(),
    GameComponentRegistration::of::<countdown::Countdown>(),
];

pub fn register() -> Result<()> {
    register_game_components(&REGISTRATIONS)
}

struct Patrol {
    origin: Vec3,
    enabled: bool,
    speed: f32,
    range: f32,
}

impl GameComponent for Patrol {
    const SCRIPT_FIELDS: &'static [GameScriptField<Self>] = &[
        GameScriptField::boolean(
            &CURRENT_FIELDS[0],
            |p, _| p.enabled,
            Some(|p, v| p.enabled = v),
        ),
        GameScriptField::number(&CURRENT_FIELDS[1], |p, _| p.speed, Some(|p, v| p.speed = v)),
        GameScriptField::number(&CURRENT_FIELDS[2], |p, _| p.range, Some(|p, v| p.range = v)),
        GameScriptField::number(
            &DISTANCE,
            |p, translation| translation[0] - p.origin.x,
            None,
        ),
    ];
    const SCHEMAS: &'static [ComponentDescriptor] = &[
        ComponentDescriptor::game(PATROL_ID, 1, "Patrol", &LEGACY_FIELDS),
        ComponentDescriptor::game(PATROL_ID, 2, "Patrol", &CURRENT_FIELDS),
    ];

    fn field_description(field: &str) -> Option<&'static str> {
        match field {
            "enabled" => Some("Enable automatic movement along the patrol path."),
            "distance" => Some("Current local X displacement from the starting point."),
            "range" => Some("Distance from the starting point to the end of the patrol."),
            "speed" => Some("Travel speed along the patrol path."),
            _ => None,
        }
    }

    fn from_record(record: &ComponentRecord, local_translation: [f32; 3]) -> Result<Self> {
        let schema = record.descriptor().context("missing patrol schema")?;
        let value = |id| {
            schema
                .fields
                .iter()
                .find(|field| field.id == id)
                .map(|field| record.field(field))
        };
        let (Some(ComponentValue::Bool(enabled)), Some(ComponentValue::Number(speed))) =
            (value("enabled"), value("speed"))
        else {
            anyhow::bail!("patrol schema is missing enabled or speed");
        };
        let ComponentValue::Number(range) = value("range").unwrap_or(RANGE.default) else {
            anyhow::bail!("patrol range must be a number");
        };
        Ok(Self {
            origin: Vec3::from_array(local_translation),
            enabled,
            speed,
            range,
        })
    }

    fn add_systems(runtime: &mut Runtime) {
        runtime.add_fixed_system(
            PATROL_ID,
            Access::new().read::<Self>().write::<Pose>(),
            |context| {
                let seconds = context.time().tick as f64 / f64::from(FIXED_HZ);
                let mut outcome = Ok(());
                context
                    .components
                    .for_each_read_write::<Self, Pose>(|_, patrol, pose| {
                        if patrol.enabled
                            && let Err(error) =
                                pose.set_fixed_translation(patrol.translation(seconds))
                        {
                            outcome = Err(SystemError::Execution(error.into()));
                        }
                    })?;
                outcome
            },
        );
    }

    fn migrate(from: u32, to: u32, fields: &mut Map<String, Value>) -> Result<()> {
        anyhow::ensure!((from, to) == (1, 2), "unsupported Patrol migration");
        fields.entry("speed").or_insert(json!(LEGACY_SPEED.default));
        Ok(())
    }
}

impl Patrol {
    fn translation(&self, seconds: f64) -> Vec3 {
        let range = f64::from(self.range);
        let traveled = (seconds * f64::from(self.speed)).rem_euclid(2.0 * range);
        self.origin + Vec3::X * (range - (range - traveled).abs()) as f32
    }
}
