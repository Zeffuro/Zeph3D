use std::sync::Arc;

use anyhow::{Result, bail};
use serde_json::{Map, Value};
use zeph_asset::AssetId;

use crate::script_properties::OVERRIDE_PREFIX;

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent, decode_script_override_asset,
};

pub const WASM_SCRIPT_ID: &str = "zeph/wasm-script";
const SOURCE: ComponentField = ComponentField {
    id: "source",
    label: "Script",
    kind: ComponentFieldKind::Asset {
        namespace: "plugin",
    },
    default: ComponentValue::Unset,
};
const ENABLED: ComponentField = ComponentField {
    id: "enabled",
    label: "Enabled",
    kind: ComponentFieldKind::Bool,
    default: ComponentValue::Bool(true),
};

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: WASM_SCRIPT_ID,
    version: 1,
    label: "Rust Script",
    fields: &[SOURCE, ENABLED],
    decode,
    migrate_from: None,
};

#[derive(Debug, PartialEq)]
pub(crate) struct Binding {
    source: Option<AssetId>,
    pub(super) property_assets: Vec<AssetId>,
    enabled: bool,
}

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let mut binding = Binding {
        source: None,
        property_assets: Vec::new(),
        enabled: true,
    };
    for (id, value) in fields {
        if id.starts_with(OVERRIDE_PREFIX) {
            binding
                .property_assets
                .extend(decode_script_override_asset(id, value, "plugin")?);
            continue;
        }
        match id.as_str() {
            "source" => binding.source = SOURCE.decode_asset(value, "plugin")?,
            "enabled" => {
                let ComponentValue::Bool(enabled) = ENABLED.decode(value)? else {
                    unreachable!("Rust Script enabled field is a boolean");
                };
                binding.enabled = enabled;
            }
            _ => bail!("unknown Rust Script field {id:?}"),
        }
    }
    Ok(DecodedComponent::Wasm(Arc::new(binding)))
}

impl ComponentSet {
    pub(crate) fn wasm_source(&self) -> Option<&AssetId> {
        self.wasm_binding()?.source.as_ref()
    }

    pub(crate) fn active_wasm(&self) -> Option<&AssetId> {
        let binding = self.wasm_binding()?;
        binding.enabled.then_some(binding.source.as_ref()?)
    }

    fn wasm_binding(&self) -> Option<&Binding> {
        match &self.get(WASM_SCRIPT_ID)?.decoded {
            DecodedComponent::Wasm(binding) => Some(binding),
            _ => None,
        }
    }
}
