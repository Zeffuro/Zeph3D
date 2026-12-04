use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use zeph_asset::AssetId;

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent,
};

pub const PROJECTED_DECAL_ID: &str = "zeph/projected-decal";
const TEXTURE: ComponentField = map("texture", "Texture");
const NORMAL: ComponentField = map("normal", "Normal Map");
const ORM: ComponentField = map("orm", "Occlusion, Roughness, Metallic");
const EMISSION: ComponentField = map("emission", "Emission Map");
const LIT: ComponentField = ComponentField {
    id: "affect_material",
    label: "Affect HDR Material",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(false),
};
const ENABLED: ComponentField = ComponentField {
    id: "enabled",
    label: "Enabled",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(true),
};
const OPACITY: ComponentField = weight("opacity", "Opacity", 1.0, 1.0);
const ALBEDO: ComponentField = weight("albedo_mix", "Color Mix", 1.0, 1.0);
const NORMAL_SCALE: ComponentField = weight("normal_strength", "Normal Strength", 1.0, 2.0);
const EMISSION_GAIN: ComponentField = weight("emission_energy", "Emission Energy", 1.0, 16.0);

const fn map(id: &'static str, label: &'static str) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Asset {
            namespace: "texture",
        },
        default: ComponentValue::Unset,
    }
}

const fn weight(id: &'static str, label: &'static str, default: f32, max: f32) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number {
            min: 0.0,
            max,
            units: "",
        },
        default: ComponentValue::Number(default),
    }
}

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: PROJECTED_DECAL_ID,
    version: 1,
    label: "Projected Decal",
    fields: &[
        ENABLED,
        TEXTURE,
        OPACITY,
        LIT,
        ALBEDO,
        NORMAL,
        NORMAL_SCALE,
        ORM,
        EMISSION,
        EMISSION_GAIN,
    ],
    decode,
    migrate_from: None,
};

#[derive(Debug, PartialEq)]
pub(crate) struct ProjectedDecal {
    pub texture: Option<AssetId>,
    pub enabled: bool,
    pub opacity: f32,
    pub affect_material: bool,
    pub normal: Option<AssetId>,
    pub orm: Option<AssetId>,
    pub emission: Option<AssetId>,
    pub albedo_mix: f32,
    pub normal_strength: f32,
    pub emission_energy: f32,
}

impl ProjectedDecal {
    pub fn maps(&self) -> impl Iterator<Item = (&AssetId, bool)> {
        [
            (self.texture.as_ref(), true),
            (self.normal.as_ref(), false),
            (self.orm.as_ref(), false),
            (self.emission.as_ref(), true),
        ]
        .into_iter()
        .filter_map(|(id, srgb)| Some((id?, srgb)))
    }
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
    let boolean = |field: &ComponentField| -> Result<bool> {
        let ComponentValue::Bool(value) = value(field)? else {
            unreachable!()
        };
        Ok(value)
    };
    let number = |field: &ComponentField| -> Result<f32> {
        let ComponentValue::Number(value) = value(field)? else {
            unreachable!()
        };
        Ok(value)
    };
    let asset = |field: &ComponentField| -> Result<Option<AssetId>> {
        let texture = fields
            .get(field.id)
            .map(|texture| field.decode_asset(texture, "texture"))
            .transpose()
            .with_context(|| format!("invalid decal {}", field.label))?
            .flatten();
        ensure!(
            !texture
                .as_ref()
                .and_then(|id| id.as_str().strip_prefix("texture/gltf/"))
                .is_some_and(|suffix| suffix.len() == 64
                    && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())),
            "decal texture must be a standalone cooked texture"
        );
        Ok(texture)
    };
    Ok(DecodedComponent::ProjectedDecal(Arc::new(ProjectedDecal {
        texture: asset(&TEXTURE)?,
        enabled: boolean(&ENABLED)?,
        opacity: number(&OPACITY)?,
        affect_material: boolean(&LIT)?,
        normal: asset(&NORMAL)?,
        orm: asset(&ORM)?,
        emission: asset(&EMISSION)?,
        albedo_mix: number(&ALBEDO)?,
        normal_strength: number(&NORMAL_SCALE)?,
        emission_energy: number(&EMISSION_GAIN)?,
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
