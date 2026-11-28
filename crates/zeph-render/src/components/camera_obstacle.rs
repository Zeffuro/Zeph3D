use anyhow::{Context, Result};
use glam::Vec3;
use serde_json::{Map, Value};

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent,
};

pub const CAMERA_OBSTACLE_ID: &str = "zeph/camera-obstacle";

const fn half_extent(id: &'static str, label: &'static str) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number {
            min: 0.001,
            max: 100_000.0,
            units: "scene units",
        },
        default: ComponentValue::Number(1.0),
    }
}

const FIELDS: [ComponentField; 4] = [
    ComponentField {
        id: "enabled",
        label: "Enabled",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(true),
    },
    half_extent("half_x", "Half extent X"),
    half_extent("half_y", "Half extent Y"),
    half_extent("half_z", "Half extent Z"),
];

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: CAMERA_OBSTACLE_ID,
    version: 1,
    label: "Camera Obstacle",
    fields: &FIELDS,
    decode,
    migrate_from: None,
};

fn decode(fields: &Map<String, Value>) -> Result<DecodedComponent> {
    let mut values = FIELDS.map(|field| field.default);
    for (id, value) in fields {
        let index = FIELDS
            .iter()
            .position(|field| field.id == id)
            .with_context(|| format!("unknown camera obstacle field {id:?}"))?;
        values[index] = FIELDS[index].decode(value)?;
    }
    let [
        ComponentValue::Bool(enabled),
        ComponentValue::Number(x),
        ComponentValue::Number(y),
        ComponentValue::Number(z),
    ] = values
    else {
        unreachable!("invalid camera obstacle descriptor")
    };
    Ok(DecodedComponent::CameraObstacle(
        enabled.then_some(Vec3::new(x, y, z)),
    ))
}

impl ComponentSet {
    pub(crate) fn camera_obstacle(&self) -> Option<Vec3> {
        match self.get(CAMERA_OBSTACLE_ID)?.decoded {
            DecodedComponent::CameraObstacle(half_extents) => half_extents,
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_obstacle_edits_validate_and_round_trip() -> Result<()> {
        let mut components = ComponentSet::default();
        assert_eq!(components.camera_obstacle(), None);
        components.set_present(CAMERA_OBSTACLE_ID, true)?;
        assert_eq!(components.camera_obstacle(), Some(Vec3::ONE));

        components.set_field(
            CAMERA_OBSTACLE_ID,
            "half_x",
            Some(ComponentValue::Number(2.0)),
        )?;
        let original = components.clone();
        let bad_edit = [
            ("enabled".to_owned(), Some(ComponentValue::Bool(false))),
            ("half_y".to_owned(), Some(ComponentValue::Number(0.0))),
        ]
        .into();
        let error = components
            .set_fields(CAMERA_OBSTACLE_ID, &bad_edit)
            .unwrap_err();
        assert!(error.to_string().contains("half_y"));
        assert_eq!(components, original);

        components.set_field(
            CAMERA_OBSTACLE_ID,
            "enabled",
            Some(ComponentValue::Bool(false)),
        )?;
        assert_eq!(components.camera_obstacle(), None);
        let mut loaded: ComponentSet = serde_json::from_value(serde_json::to_value(&components)?)?;
        assert_eq!(loaded, components);
        loaded.set_field(CAMERA_OBSTACLE_ID, "enabled", None)?;
        assert_eq!(loaded.camera_obstacle(), Some(Vec3::new(2.0, 1.0, 1.0)));
        Ok(())
    }
}
