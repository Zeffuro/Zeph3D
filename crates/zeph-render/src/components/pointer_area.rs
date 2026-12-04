use anyhow::{Context, Result};
use glam::{Vec2, Vec3};
use serde_json::{Map, Value};

use super::{
    ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentSet, ComponentValue,
    DecodedComponent, PointerArea,
};

pub const POINTER_AREA_ID: &str = "zeph/pointer-area";

const fn dimension(id: &'static str, label: &'static str) -> ComponentField {
    ComponentField {
        id,
        label,
        kind: ComponentFieldKind::Number {
            min: 0.001,
            max: 100_000.0,
            units: "local units",
        },
        default: ComponentValue::Number(1.0),
    }
}

const FIELDS: [ComponentField; 4] = [
    dimension("width", "Width"),
    dimension("height", "Height"),
    dimension("depth", "Depth"),
    ComponentField {
        id: "planar",
        label: "Planar (XY rectangle)",
        kind: ComponentFieldKind::Bool,
        default: ComponentValue::Bool(false),
    },
];

pub(super) const DESCRIPTOR: ComponentDescriptor = ComponentDescriptor {
    id: POINTER_AREA_ID,
    version: 1,
    label: "Pointer Area",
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
            .with_context(|| format!("unknown pointer area field {id:?}"))?;
        values[index] = FIELDS[index].decode(value)?;
    }
    let [
        ComponentValue::Number(width),
        ComponentValue::Number(height),
        ComponentValue::Number(depth),
        ComponentValue::Bool(planar),
    ] = values
    else {
        unreachable!("invalid pointer area descriptor")
    };
    let area = if planar {
        PointerArea::Rectangle {
            half_size: Vec2::new(width, height) * 0.5,
        }
    } else {
        PointerArea::Box {
            half_size: Vec3::new(width, height, depth) * 0.5,
        }
    };
    Ok(DecodedComponent::PointerArea(area))
}

impl ComponentSet {
    pub fn pointer_area(&self) -> Option<PointerArea> {
        match self.get(POINTER_AREA_ID)?.decoded {
            DecodedComponent::PointerArea(area) => Some(area),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn pointer_area_round_trips_validated_dimensions_without_adding_a_collider() -> Result<()> {
        let mut components = ComponentSet::default();
        assert_eq!(components.pointer_area(), None);
        components.set_present(POINTER_AREA_ID, true)?;
        assert_eq!(
            components.pointer_area(),
            Some(PointerArea::Box {
                half_size: Vec3::splat(0.5),
            }),
        );
        assert!(components.collider_2d().is_none());
        assert!(!components.has_box_collider_3d());

        components.set_fields(
            POINTER_AREA_ID,
            &[
                ("width".to_owned(), Some(ComponentValue::Number(4.0))),
                ("height".to_owned(), Some(ComponentValue::Number(2.0))),
                ("depth".to_owned(), Some(ComponentValue::Number(6.0))),
                ("planar".to_owned(), Some(ComponentValue::Bool(true))),
            ]
            .into(),
        )?;
        let before = components.clone();
        let invalid = [
            ("width".to_owned(), Some(ComponentValue::Number(3.0))),
            ("depth".to_owned(), Some(ComponentValue::Number(0.0))),
        ]
        .into();
        let error = components
            .set_fields(POINTER_AREA_ID, &invalid)
            .unwrap_err();
        assert!(error.to_string().contains("depth"));
        assert_eq!(components, before);

        let mut loaded: ComponentSet = serde_json::from_value(serde_json::to_value(&components)?)?;
        assert_eq!(loaded, components);
        assert_eq!(
            loaded.pointer_area(),
            Some(PointerArea::Rectangle {
                half_size: Vec2::new(2.0, 1.0),
            }),
        );
        loaded.set_field(POINTER_AREA_ID, "planar", None)?;
        assert_eq!(
            loaded.pointer_area(),
            Some(PointerArea::Box {
                half_size: Vec3::new(2.0, 1.0, 3.0),
            }),
        );
        loaded.set_present(super::super::BOX_COLLIDER_3D_ID, true)?;
        assert!(loaded.has_box_collider_3d());
        assert!(loaded.pointer_area().is_some());

        let opaque: ComponentSet = serde_json::from_value(json!([{
            "type": POINTER_AREA_ID, "version": 2, "fields": {"shape": "sphere"}
        }]))?;
        assert_eq!(opaque.pointer_area(), None);
        assert_eq!(opaque.get(POINTER_AREA_ID).unwrap().version(), 2);
        Ok(())
    }
}
