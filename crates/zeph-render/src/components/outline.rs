use anyhow::{Result, ensure};
use serde_json::{Map, Value};

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent,
};

pub const OUTLINE_ID: &str = "zeph/outline";

const fn number(
    id: &'static str,
    label: &'static str,
    min: f32,
    max: f32,
    value: f32,
) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number {
            min,
            max,
            units: "",
        },
        default: ComponentValue::Number(value),
    }
}

const FIELDS: [ComponentField; 7] = [
    ComponentField {
        id: "enabled",
        label: "Enabled",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(true),
    },
    number("width", "Width", 1.0, 8.0, 3.0),
    number("red", "Red", 0.0, 1.0, 0.015),
    number("green", "Green", 0.0, 1.0, 0.01),
    number("blue", "Blue", 0.0, 1.0, 0.025),
    ComponentField {
        id: "pixelated",
        label: "Pixelated edge",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(false),
    },
    ComponentField {
        id: "on_hover",
        label: "Only on pointer hover",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(false),
    },
];

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: OUTLINE_ID,
    version: 1,
    label: "Outline",
    fields: &FIELDS,
    decode,
    migrate_from: None,
};

pub(crate) use zeph_gameplay::OutlineStyle as Outline;

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    for id in fields.keys() {
        ensure!(
            FIELDS.iter().any(|field| field.id == id),
            "unknown outline field {id:?}"
        );
    }
    let value = |field: &ComponentField| {
        fields
            .get(field.id)
            .map_or_else(|| Ok(field.default.clone()), |value| field.decode(value))
    };
    let number = |index: usize| -> Result<f32> {
        let ComponentValue::Number(number) = value(&FIELDS[index])? else {
            unreachable!("numeric outline field")
        };
        Ok(number)
    };
    let enabled = value(&FIELDS[0])? == ComponentValue::Bool(true);
    let outline = Outline {
        enabled,
        width: number(1)?,
        color: [number(2)?, number(3)?, number(4)?],
        pixelated: value(&FIELDS[5])? == ComponentValue::Bool(true),
        on_hover: value(&FIELDS[6])? == ComponentValue::Bool(true),
    };
    Ok(DecodedComponent::Outline(outline))
}

impl ComponentSet {
    pub(crate) fn outline(&self) -> Option<Outline> {
        match self.get(OUTLINE_ID)?.decoded {
            DecodedComponent::Outline(settings) => Some(settings),
            _ => None,
        }
    }
}
