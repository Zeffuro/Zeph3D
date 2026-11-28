use std::sync::Arc;

use anyhow::{Context, Result};
use serde_json::{Map, Value};
use zeph_asset::AssetId;

use crate::script_properties::OVERRIDE_PREFIX;

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent, decode_script_override_asset,
};

pub const LUAU_SCRIPT_ID: &str = "zeph/luau-script";
const SOURCE: ComponentField = ComponentField {
    id: "source",
    label: "Script",
    kind: ComponentFieldKind::Asset {
        namespace: "script",
    },
    default: ComponentValue::Unset,
};
const SPEED: ComponentField = ComponentField {
    id: "speed",
    label: "Speed",
    kind: ComponentFieldKind::Number {
        min: -16.0,
        max: 16.0,
        units: "units/s",
    },
    default: ComponentValue::Number(1.0),
};
const ENABLED: ComponentField = ComponentField {
    id: "enabled",
    label: "Enabled",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(true),
};
const FIELDS: [ComponentField; 3] = [SOURCE, SPEED, ENABLED];

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: LUAU_SCRIPT_ID,
    version: 1,
    label: "Luau Script",
    fields: &FIELDS,
    decode,
    migrate_from: None,
};

#[derive(Debug, PartialEq)]
pub(crate) struct Binding {
    pub(crate) source: Option<AssetId>,
    pub(crate) speed: f32,
    pub(super) property_assets: Vec<AssetId>,
    enabled: bool,
}

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let mut binding = Binding {
        source: None,
        speed: 1.0,
        property_assets: Vec::new(),
        enabled: true,
    };
    for (id, value) in fields {
        if id.starts_with(OVERRIDE_PREFIX) {
            binding
                .property_assets
                .extend(decode_script_override_asset(id, value, "script")?);
            continue;
        }
        let field = FIELDS
            .iter()
            .find(|field| field.id == id)
            .with_context(|| format!("unknown Luau Script field {id:?}"))?;
        if field.id == SOURCE.id {
            binding.source = SOURCE.decode_asset(value, "script")?;
        } else {
            match field.decode(value)? {
                ComponentValue::Number(speed) => binding.speed = speed,
                ComponentValue::Bool(enabled) => binding.enabled = enabled,
                _ => unreachable!("Luau Script schema admits a number and a boolean"),
            }
        }
    }
    Ok(DecodedComponent::Luau(Arc::new(binding)))
}

impl ComponentSet {
    pub(crate) fn luau_source(&self) -> Option<&AssetId> {
        self.luau_binding()?.source.as_ref()
    }

    pub(crate) fn active_luau(&self) -> Option<(&AssetId, f32)> {
        let binding = self.luau_binding()?;
        binding
            .enabled
            .then_some((binding.source.as_ref()?, binding.speed))
    }

    fn luau_binding(&self) -> Option<&Binding> {
        match &self.get(LUAU_SCRIPT_ID)?.decoded {
            DecodedComponent::Luau(binding) => Some(binding),
            _ => None,
        }
    }
}
