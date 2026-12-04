use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use zeph_render::components::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentRecord, ComponentValue,
    GameComponent, GameScriptField,
};
use zeph_scene::{FIXED_HZ, Runtime};
use zeph_schedule::Access;

pub(super) const COUNTDOWN_ID: &str = "showcase/countdown";
const DEFAULT_DURATION: f32 = 3.0;
const MAX_DURATION: f32 = 600.0;
const MILLIS_PER_SECOND: f32 = 1000.0;
const LEGACY_DURATION: ComponentField = ComponentField {
    id: "duration_ms",
    label: "Duration",
    kind: ComponentFieldKind::Number {
        min: 0.0,
        max: MAX_DURATION * MILLIS_PER_SECOND,
        units: "ms",
    },
    default: ComponentValue::Number(DEFAULT_DURATION * MILLIS_PER_SECOND),
};
const DURATION: ComponentField = ComponentField {
    id: "duration",
    label: "Duration",
    kind: ComponentFieldKind::Number {
        min: 0.0,
        max: MAX_DURATION,
        units: "s",
    },
    default: ComponentValue::Number(DEFAULT_DURATION),
};
const ENABLED: ComponentField = ComponentField {
    id: "enabled",
    label: "Enabled",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(true),
};
static REMAINING: ComponentField = ComponentField {
    id: "remaining",
    label: "Remaining Time",
    kind: DURATION.kind,
    default: DURATION.default,
};
static COMPLETE: ComponentField = ComponentField {
    id: "complete",
    label: "Complete",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(false),
};
static LEGACY_FIELDS: [ComponentField; 1] = [LEGACY_DURATION];
static CURRENT_FIELDS: [ComponentField; 2] = [DURATION, ENABLED];

pub(super) struct Countdown {
    duration: f32,
    enabled: bool,
    elapsed_ticks: u32,
}

impl Countdown {
    fn elapsed(&self) -> f32 {
        self.elapsed_ticks as f32 / FIXED_HZ as f32
    }

    fn remaining(&self) -> f32 {
        (self.duration - self.elapsed()).max(0.0)
    }

    fn complete(&self) -> bool {
        self.elapsed() >= self.duration
    }

    fn tick(&mut self) {
        if self.enabled && !self.complete() {
            self.elapsed_ticks += 1;
        }
    }
}

impl GameComponent for Countdown {
    const SCHEMAS: &'static [ComponentDescriptor] = &[
        ComponentDescriptor::game(COUNTDOWN_ID, 1, "Countdown", &LEGACY_FIELDS),
        ComponentDescriptor::game(COUNTDOWN_ID, 2, "Countdown", &CURRENT_FIELDS),
    ];
    const SCRIPT_FIELDS: &'static [GameScriptField<Self>] = &[
        GameScriptField::number(
            &CURRENT_FIELDS[0],
            |timer, _| timer.duration,
            Some(|timer, v| timer.duration = v),
        ),
        GameScriptField::boolean(
            &CURRENT_FIELDS[1],
            |timer, _| timer.enabled,
            Some(|timer, v| timer.enabled = v),
        ),
        GameScriptField::number(&REMAINING, |timer, _| timer.remaining(), None),
        GameScriptField::boolean(&COMPLETE, |timer, _| timer.complete(), None),
    ];

    fn field_description(field: &str) -> Option<&'static str> {
        match field {
            "duration_ms" => Some("Time needed to finish the countdown in milliseconds."),
            "duration" => Some("Time needed to finish the countdown in seconds."),
            "enabled" => Some("Advance the countdown while enabled."),
            "remaining" => Some("Seconds left before the countdown completes."),
            "complete" => Some("Whether the countdown has reached its duration."),
            _ => None,
        }
    }

    fn from_record(record: &ComponentRecord, _local_translation: [f32; 3]) -> Result<Self> {
        let legacy = record.version() == 1;
        let duration_field = if legacy {
            &LEGACY_FIELDS[0]
        } else {
            &CURRENT_FIELDS[0]
        };
        let (ComponentValue::Number(duration), ComponentValue::Bool(enabled)) = (
            record.field(duration_field),
            record.field(&CURRENT_FIELDS[1]),
        ) else {
            anyhow::bail!("countdown schema is missing numeric duration or boolean enabled");
        };
        Ok(Self {
            duration: if legacy {
                duration / MILLIS_PER_SECOND
            } else {
                duration
            },
            enabled,
            elapsed_ticks: 0,
        })
    }

    fn add_systems(runtime: &mut Runtime) {
        runtime.add_fixed_system(COUNTDOWN_ID, Access::new().write::<Self>(), |context| {
            context
                .components
                .for_each_mut::<Self>(|_, timer| timer.tick())
        });
    }

    fn migrate(from: u32, to: u32, fields: &mut Map<String, Value>) -> Result<()> {
        ensure!((from, to) == (1, 2), "unsupported Countdown migration");
        let duration = fields
            .remove(LEGACY_DURATION.id)
            .map(|value| {
                value
                    .as_f64()
                    .map(|millis| millis as f32 / MILLIS_PER_SECOND)
                    .context("countdown duration in milliseconds must be numeric")
            })
            .transpose()?
            .unwrap_or(DEFAULT_DURATION);
        fields.insert(DURATION.id.to_owned(), json!(duration));
        fields.entry(ENABLED.id).or_insert(json!(ENABLED.default));
        Ok(())
    }
}
