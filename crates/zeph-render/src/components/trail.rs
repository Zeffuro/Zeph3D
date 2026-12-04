use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
#[cfg(any(feature = "luau", feature = "wasm"))]
use zeph_gameplay::properties::PropertyValue;
use zeph_gameplay::properties::references::{NativeField, NativeKind};

use crate::{EntityScene, geometry::QUAD_VERTICES};

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent,
};

pub const MOVEMENT_TRAIL_ID: &str = "zeph/movement-trail";
pub(crate) const MAX_SCENE_SEGMENTS: usize = 64;

impl EntityScene {
    pub(crate) fn movement_trails(&self) -> impl Iterator<Item = (&str, MovementTrail)> {
        self.entities.iter().filter_map(|entity| {
            let settings = entity.components.movement_trail()?;
            Some((entity.id.as_str(), settings))
        })
    }

    pub(crate) fn movement_trail_segments(&self) -> usize {
        self.movement_trails()
            .map(|(_, settings)| settings.max_segments)
            .sum()
    }

    pub(crate) fn validate_movement_trails(&self) -> Result<()> {
        ensure!(
            self.movement_trail_segments() <= MAX_SCENE_SEGMENTS,
            "Movement Trails support up to {MAX_SCENE_SEGMENTS} total segments per scene"
        );
        Ok(())
    }

    pub(crate) fn movement_trail_vertex_budget(&self) -> usize {
        self.movement_trail_segments() * QUAD_VERTICES
    }
}

const fn toggle(id: &'static str, label: &'static str, default: bool) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(default),
    }
}

const fn integer(id: &'static str, label: &'static str, max: i16, default: f32) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Integer { min: 1, max },
        default: ComponentValue::Number(default),
    }
}

const fn distance(
    id: &'static str,
    label: &'static str,
    min: f32,
    max: f32,
    default: f32,
) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number {
            min,
            max,
            units: "scene units",
        },
        default: ComponentValue::Number(default),
    }
}

const fn channel(id: &'static str, label: &'static str, default: f32) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number {
            min: 0.0,
            max: 1.0,
            units: "",
        },
        default: ComponentValue::Number(default),
    }
}

const FIELDS: [ComponentField; 11] = [
    toggle("enabled", "Enabled", true),
    toggle("camera_facing", "Face Camera in 3D", false),
    integer("lifetime_ticks", "Lifetime (ticks)", 120, 24.0),
    integer("max_segments", "Maximum Segments", 32, 16.0),
    distance("min_distance", "Sample Spacing", 0.001, 16.0, 0.06),
    distance("break_distance", "Break Distance", 0.002, 128.0, 3.0),
    distance("width", "Width", 0.005, 8.0, 0.16),
    channel("red", "Red", 0.18),
    channel("green", "Green", 0.8),
    channel("blue", "Blue", 1.0),
    channel("alpha", "Opacity", 0.85),
];

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: MOVEMENT_TRAIL_ID,
    version: 1,
    label: "Movement Trail",
    fields: &FIELDS,
    decode,
    migrate_from: None,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MovementTrail {
    pub(crate) enabled: bool,
    pub(crate) camera_facing: bool,
    pub(crate) lifetime_ticks: u64,
    pub(crate) max_segments: usize,
    pub(crate) min_distance: f32,
    pub(crate) break_distance: f32,
    pub(crate) width: f32,
    pub(crate) color: [f32; 4],
}

pub(super) fn script_fields() -> impl Iterator<Item = (&'static ComponentField, NativeField)> {
    DESCRIPTOR.fields.iter().map(|field| {
        let kind = match field.kind {
            ComponentFieldKind::Bool => NativeKind::Bool,
            ComponentFieldKind::Number { min, max, .. } => NativeKind::Number { min, max },
            ComponentFieldKind::Integer { min, max } => NativeKind::Number {
                min: f32::from(min),
                max: f32::from(max),
            },
            _ => unreachable!("Movement Trail field type"),
        };
        let writable = matches!(
            field.id,
            "enabled" | "camera_facing" | "width" | "red" | "green" | "blue" | "alpha"
        );
        (
            field,
            NativeField {
                component: MOVEMENT_TRAIL_ID,
                id: field.id,
                kind,
                writable,
            },
        )
    })
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) struct MovementTrailScriptFields;

#[cfg(any(feature = "luau", feature = "wasm"))]
impl zeph_scene::NativeScriptFields for MovementTrailScriptFields {
    type Component = MovementTrail;

    fn fields() -> impl Iterator<Item = NativeField> {
        script_fields().map(|(_, field)| field)
    }

    fn read(value: &MovementTrail, member: usize, _: [f32; 3]) -> PropertyValue {
        match FIELDS[member].id {
            "enabled" => PropertyValue::Bool(value.enabled),
            "camera_facing" => PropertyValue::Bool(value.camera_facing),
            "lifetime_ticks" => PropertyValue::Number(value.lifetime_ticks as f32),
            "max_segments" => PropertyValue::Number(value.max_segments as f32),
            "min_distance" => PropertyValue::Number(value.min_distance),
            "break_distance" => PropertyValue::Number(value.break_distance),
            "width" => PropertyValue::Number(value.width),
            "red" => PropertyValue::Number(value.color[0]),
            "green" => PropertyValue::Number(value.color[1]),
            "blue" => PropertyValue::Number(value.color[2]),
            "alpha" => PropertyValue::Number(value.color[3]),
            _ => unreachable!("Movement Trail field"),
        }
    }

    fn write(value: &mut MovementTrail, member: usize, change: PropertyValue) {
        match (FIELDS[member].id, change) {
            ("enabled", PropertyValue::Bool(enabled)) => value.enabled = enabled,
            ("camera_facing", PropertyValue::Bool(camera_facing)) => {
                value.camera_facing = camera_facing;
            }
            ("width", PropertyValue::Number(width)) => value.width = width,
            ("red", PropertyValue::Number(red)) => value.color[0] = red,
            ("green", PropertyValue::Number(green)) => value.color[1] = green,
            ("blue", PropertyValue::Number(blue)) => value.color[2] = blue,
            ("alpha", PropertyValue::Number(alpha)) => value.color[3] = alpha,
            _ => unreachable!("validated Movement Trail write"),
        }
    }
}

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let mut values = FIELDS.map(|field| field.default);
    for (id, value) in fields {
        let index = FIELDS
            .iter()
            .position(|field| field.id == id)
            .with_context(|| format!("unknown Movement Trail field {id:?}"))?;
        values[index] = FIELDS[index].decode(value)?;
    }
    let [
        ComponentValue::Bool(enabled),
        ComponentValue::Bool(camera_facing),
        ComponentValue::Number(lifetime_ticks),
        ComponentValue::Number(max_segments),
        ComponentValue::Number(min_distance),
        ComponentValue::Number(break_distance),
        ComponentValue::Number(width),
        ComponentValue::Number(red),
        ComponentValue::Number(green),
        ComponentValue::Number(blue),
        ComponentValue::Number(alpha),
    ] = values
    else {
        unreachable!("invalid Movement Trail descriptor")
    };
    ensure!(
        break_distance > min_distance,
        "Movement Trail Break Distance must exceed Sample Spacing"
    );
    Ok(DecodedComponent::MovementTrail(MovementTrail {
        enabled,
        camera_facing,
        lifetime_ticks: lifetime_ticks as u64,
        max_segments: max_segments as usize,
        min_distance,
        break_distance,
        width,
        color: [red, green, blue, alpha],
    }))
}

impl ComponentSet {
    pub(crate) fn movement_trail(&self) -> Option<MovementTrail> {
        match self.get(MOVEMENT_TRAIL_ID)?.decoded {
            DecodedComponent::MovementTrail(trail) => Some(trail),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movement_trail_reference_schema_exposes_authoring_types_and_write_access() {
        let schema = crate::editing::property_schema();
        let fields = schema["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|schema| schema["id"] == MOVEMENT_TRAIL_ID)
            .unwrap()["referenced_fields"]
            .as_array()
            .unwrap();

        assert_eq!(fields.len(), FIELDS.len());
        for (reference, authored) in fields.iter().zip(&FIELDS) {
            assert_eq!(reference["id"], authored.id);
            assert_eq!(reference["kind"], serde_json::json!(authored.kind));
            assert_eq!(reference["read"], true);
            assert_eq!(
                reference["write"],
                !matches!(
                    authored.id,
                    "lifetime_ticks" | "max_segments" | "min_distance" | "break_distance"
                ),
                "{}",
                authored.id
            );
        }
    }

    #[test]
    fn movement_trail_rejects_invalid_edits_and_preserves_settings() -> Result<()> {
        let mut components = ComponentSet::default();
        components.set_present(MOVEMENT_TRAIL_ID, true)?;
        let defaults = components.movement_trail().unwrap();
        assert_eq!(defaults.max_segments, 16);
        assert_eq!(defaults.lifetime_ticks, 24);
        assert_eq!(defaults.color, [0.18, 0.8, 1.0, 0.85]);
        assert!(!defaults.camera_facing);
        assert!(defaults.enabled);

        for (field, value) in [
            ("lifetime_ticks", 121.0),
            ("max_segments", 2.5),
            ("break_distance", 0.03),
            ("alpha", 1.1),
        ] {
            assert!(
                components
                    .set_field(
                        MOVEMENT_TRAIL_ID,
                        field,
                        Some(ComponentValue::Number(value))
                    )
                    .is_err(),
                "{field} accepted {value}",
            );
            assert_eq!(components.movement_trail(), Some(defaults));
        }

        components.set_fields(
            MOVEMENT_TRAIL_ID,
            &[
                ("enabled".to_owned(), Some(ComponentValue::Bool(false))),
                ("camera_facing".to_owned(), Some(ComponentValue::Bool(true))),
                (
                    "max_segments".to_owned(),
                    Some(ComponentValue::Number(32.0)),
                ),
            ]
            .into(),
        )?;
        let settings = components.movement_trail().unwrap();
        assert!(!settings.enabled && settings.camera_facing);
        assert_eq!(settings.max_segments, 32);
        Ok(())
    }
}
