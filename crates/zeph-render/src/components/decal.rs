use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use zeph_asset::AssetId;

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent,
};

pub const PROJECTED_DECAL_ID: &str = "zeph/projected-decal";
const TEXTURE: ComponentField = ComponentField {
    id: "texture",
    label: "Texture",
    kind: ComponentFieldKind::Asset {
        namespace: "texture",
    },
    default: ComponentValue::Unset,
};
const ENABLED: ComponentField = ComponentField {
    id: "enabled",
    label: "Enabled",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(true),
};
const OPACITY: ComponentField = ComponentField {
    id: "opacity",
    label: "Opacity",
    kind: ComponentFieldKind::Number {
        min: 0.0,
        max: 1.0,
        units: "",
    },
    default: ComponentValue::Number(1.0),
};

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: PROJECTED_DECAL_ID,
    version: 1,
    label: "Projected Decal",
    fields: &[TEXTURE, ENABLED, OPACITY],
    decode,
    migrate_from: None,
};

#[derive(Debug, PartialEq)]
pub(crate) struct ProjectedDecal {
    pub texture: Option<AssetId>,
    pub enabled: bool,
    pub opacity: f32,
}

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    for id in fields.keys() {
        anyhow::ensure!(
            DESCRIPTOR.fields.iter().any(|field| field.id == id),
            "unknown projected decal field {id:?}"
        );
    }
    let value = |field: &ComponentField| {
        fields
            .get(field.id)
            .map_or_else(|| Ok(field.default.clone()), |value| field.decode(value))
    };
    let ComponentValue::Bool(enabled) = value(&ENABLED)? else {
        unreachable!("invalid decal enabled descriptor");
    };
    let ComponentValue::Number(opacity) = value(&OPACITY)? else {
        unreachable!("invalid decal opacity descriptor");
    };
    let texture = fields
        .get(TEXTURE.id)
        .map(|texture| TEXTURE.decode_asset(texture, "texture"))
        .transpose()
        .context("invalid decal texture")?
        .flatten();
    ensure!(
        !texture
            .as_ref()
            .and_then(|id| id.as_str().strip_prefix("texture/gltf/"))
            .is_some_and(
                |suffix| suffix.len() == 64 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
            ),
        "decal texture must be a standalone cooked texture"
    );
    Ok(DecodedComponent::ProjectedDecal(Arc::new(ProjectedDecal {
        texture,
        enabled,
        opacity,
    })))
}

impl ComponentSet {
    pub(crate) fn projected_decal(&self) -> Option<&ProjectedDecal> {
        let record = self.get(PROJECTED_DECAL_ID)?;
        match &record.decoded {
            DecodedComponent::ProjectedDecal(decal) => Some(decal),
            _ => None,
        }
    }
}
