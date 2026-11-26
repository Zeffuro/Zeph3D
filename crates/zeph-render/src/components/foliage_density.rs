use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent,
};

const ID: &str = "zeph/foliage-density";

const fn distance_field(id: &'static str, label: &'static str, default: f32) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number {
            min: 1.0,
            max: 100_000.0,
            units: "scene units",
        },
        default: ComponentValue::Number(default),
    }
}

const FIELDS: [ComponentField; 3] = [
    distance_field("near", "Full density distance", 20.0),
    distance_field("far", "Reduced density distance", 60.0),
    ComponentField {
        id: "far_density",
        label: "Far density",
        kind: ComponentFieldKind::Number {
            min: 0.0,
            max: 1.0,
            units: "fraction",
        },
        default: ComponentValue::Number(0.5),
    },
];

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: ID,
    version: 1,
    label: "Foliage Density (Indexed HDR)",
    fields: &FIELDS,
    decode,
    migrate_from: None,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FoliageDensity {
    near: f32,
    far: f32,
    far_density: f32,
}

impl FoliageDensity {
    pub(crate) fn distance_limit(self, id: &str) -> Option<f32> {
        let hash = id.bytes().fold(2_166_136_261_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
        });
        let hash = (hash ^ (hash >> 16)).wrapping_mul(0x7feb_352d);
        let hash = (hash ^ (hash >> 15)).wrapping_mul(0x846c_a68b);
        let rank = f64::from(hash ^ (hash >> 16)) / 4_294_967_296.0;
        let keep = f64::from(self.far_density);
        (rank >= keep)
            .then(|| self.near + (self.far - self.near) * ((1.0 - rank) / (1.0 - keep)) as f32)
    }
}

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let mut values = FIELDS.map(|field| field.default);
    for (id, value) in fields {
        let index = FIELDS
            .iter()
            .position(|field| field.id == id)
            .with_context(|| format!("unknown foliage density field {id:?}"))?;
        values[index] = FIELDS[index].decode(value)?;
    }
    let [
        ComponentValue::Number(near),
        ComponentValue::Number(far),
        ComponentValue::Number(far_density),
    ] = values
    else {
        unreachable!("invalid foliage density descriptor")
    };
    ensure!(
        near < far,
        "foliage density requires the near distance to be below the far distance"
    );
    Ok(DecodedComponent::FoliageDensity(FoliageDensity {
        near,
        far,
        far_density,
    }))
}

impl ComponentSet {
    pub(crate) fn foliage_density(&self) -> Option<FoliageDensity> {
        match self.get(ID)?.decoded {
            DecodedComponent::FoliageDensity(density) if density.far_density < 1.0 => Some(density),
            _ => None,
        }
    }
}
