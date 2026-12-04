use anyhow::{Result, ensure};
use serde_json::{Map, Value};

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent,
};

pub const WORLD_SELECTABLE_ID: &str = "zeph/world-selectable";

const ORDER: ComponentField = ComponentField {
    id: "order",
    label: "Order",
    kind: ComponentFieldKind::Integer {
        min: -10_000,
        max: 10_000,
    },
    default: ComponentValue::Number(0.0),
};

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: WORLD_SELECTABLE_ID,
    version: 1,
    label: "World Selectable",
    fields: &[ORDER],
    decode,
    migrate_from: None,
};

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let order = if let Some(value) = fields.get(ORDER.id) {
        ensure!(
            fields.len() == 1,
            "World Selectable accepts only the order field"
        );
        ORDER.decode(value)?
    } else {
        ensure!(
            fields.is_empty(),
            "World Selectable accepts only the order field"
        );
        ORDER.default
    };
    let ComponentValue::Number(order) = order else {
        unreachable!("invalid World Selectable descriptor")
    };
    Ok(DecodedComponent::WorldSelectable(order as i32))
}

impl ComponentSet {
    pub fn world_selection_order(&self) -> Option<i32> {
        match self.get(WORLD_SELECTABLE_ID)?.decoded {
            DecodedComponent::WorldSelectable(order) => Some(order),
            _ => None,
        }
    }
}
