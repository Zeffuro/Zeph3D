use anyhow::{Context, Result};
use glam::Vec3;
use serde_json::{Map, Value};

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent,
};

const ID: &str = "zeph/foliage-wind";
const FIELDS: [ComponentField; 4] = [
    ComponentField {
        id: "enabled",
        label: "Enabled",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(true),
    },
    ComponentField {
        id: "x",
        label: "World X sway",
        kind: ComponentFieldKind::Number {
            min: -1.0,
            max: 1.0,
            units: "scene units",
        },
        default: ComponentValue::Number(0.06),
    },
    ComponentField {
        id: "z",
        label: "World Z sway",
        kind: ComponentFieldKind::Number {
            min: -1.0,
            max: 1.0,
            units: "scene units",
        },
        default: ComponentValue::Number(0.025),
    },
    ComponentField {
        id: "frequency",
        label: "Frequency",
        kind: ComponentFieldKind::Number {
            min: 0.1,
            max: 5.0,
            units: "Hz",
        },
        default: ComponentValue::Number(0.65),
    },
];

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: ID,
    version: 1,
    label: "Foliage Wind (Indexed HDR)",
    fields: &FIELDS,
    decode,
    migrate_from: None,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FoliageWind {
    pub amplitude: Vec3,
    pub frequency: f32,
}

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let mut values = FIELDS.map(|field| field.default);
    for (id, value) in fields {
        let index = FIELDS
            .iter()
            .position(|field| field.id == id)
            .with_context(|| format!("unknown foliage wind field {id:?}"))?;
        values[index] = FIELDS[index].decode(value)?;
    }
    let [
        ComponentValue::Bool(enabled),
        ComponentValue::Number(x),
        ComponentValue::Number(z),
        ComponentValue::Number(frequency),
    ] = values
    else {
        unreachable!("invalid foliage wind descriptor")
    };
    Ok(DecodedComponent::FoliageWind(FoliageWind {
        amplitude: if enabled {
            Vec3::new(x, 0.0, z)
        } else {
            Vec3::ZERO
        },
        frequency,
    }))
}

impl ComponentSet {
    pub(crate) fn foliage_wind(&self) -> Option<FoliageWind> {
        match self.get(ID)?.decoded {
            DecodedComponent::FoliageWind(wind) if wind.amplitude != Vec3::ZERO => Some(wind),
            _ => None,
        }
    }
}
