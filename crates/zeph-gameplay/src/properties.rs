use glam::{EulerRot, Mat3, Mat4, Quat};

use crate::OutlineStyle;

mod animation;
pub mod references;
pub use animation::{
    ANIMATION_COMPONENT_ID, ANIMATION_STATE_FIELD, AnimationInputValue, AnimationInputWatch,
    EntityAnimationProperties, MAX_ANIMATION_INPUTS,
};
pub use references::ReferenceFrame;

pub const MAX_WORLD_COMPONENT: f32 = 1_000_000.0;

pub fn valid_world_transform(matrix: Mat4) -> bool {
    let bounded = |v: f32| v.abs() <= MAX_WORLD_COMPONENT;
    let linear = Mat3::from_mat4(matrix);
    let determinant = linear.determinant();
    matrix.to_cols_array().into_iter().all(bounded)
        && determinant.is_finite()
        && determinant != 0.0
        && linear.inverse().to_cols_array().into_iter().all(bounded)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PropertyValue {
    Bool(bool),
    Number(f32),
    Vector3([f32; 3]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyKey {
    Translation,
    RotationDegrees,
    Scale,
    OutlineEnabled,
    OutlineWidth,
    OutlineRed,
    OutlineGreen,
    OutlineBlue,
    OutlinePixelated,
    OutlineOnHover,
}

impl PropertyKey {
    /// Stable field numbers for the entity-reference guest ABI.
    pub fn from_wire(code: u32) -> Option<Self> {
        Some(match code {
            1 => Self::Translation,
            2 => Self::RotationDegrees,
            3 => Self::Scale,
            4 => Self::OutlineEnabled,
            5 => Self::OutlineWidth,
            6 => Self::OutlineRed,
            7 => Self::OutlineGreen,
            8 => Self::OutlineBlue,
            9 => Self::OutlinePixelated,
            10 => Self::OutlineOnHover,
            _ => return None,
        })
    }

    pub fn resolve(component: &str, field: &str) -> Option<Self> {
        Some(match (component, field) {
            ("zeph/transform", "translation") => Self::Translation,
            ("zeph/transform", "rotation_degrees") => Self::RotationDegrees,
            ("zeph/transform", "scale") => Self::Scale,
            ("zeph/outline", "enabled") => Self::OutlineEnabled,
            ("zeph/outline", "width") => Self::OutlineWidth,
            ("zeph/outline", "red") => Self::OutlineRed,
            ("zeph/outline", "green") => Self::OutlineGreen,
            ("zeph/outline", "blue") => Self::OutlineBlue,
            ("zeph/outline", "pixelated") => Self::OutlinePixelated,
            ("zeph/outline", "on_hover") => Self::OutlineOnHover,
            _ => return None,
        })
    }

    pub fn is_outline(self) -> bool {
        !matches!(
            self,
            Self::Translation | Self::RotationDegrees | Self::Scale
        )
    }
}

/// A fixed-step snapshot for the attached entity. VMs stage changes on a copy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityProperties {
    pub translation: [f32; 3],
    pub rotation: Quat,
    pub scale: [f32; 3],
    pub rotation_driven: bool,
    pub outline: Option<OutlineStyle>,
}

impl EntityProperties {
    pub fn get(&self, key: PropertyKey) -> Option<PropertyValue> {
        use PropertyKey::*;
        use PropertyValue::*;
        Some(match key {
            Translation => Vector3(self.translation),
            RotationDegrees => {
                let (x, y, z) = self.rotation.to_euler(EulerRot::XYZ);
                Vector3([x, y, z].map(f32::to_degrees))
            }
            Scale => Vector3(self.scale),
            OutlineEnabled => Bool(self.outline?.enabled),
            OutlineWidth => Number(self.outline?.width),
            OutlineRed => Number(self.outline?.color[0]),
            OutlineGreen => Number(self.outline?.color[1]),
            OutlineBlue => Number(self.outline?.color[2]),
            OutlinePixelated => Bool(self.outline?.pixelated),
            OutlineOnHover => Bool(self.outline?.on_hover),
        })
    }

    pub fn set(&mut self, key: PropertyKey, value: PropertyValue) -> Result<(), &'static str> {
        use PropertyKey::*;
        use PropertyValue::*;
        if key.is_outline() {
            let mut style = self.outline.ok_or("entity has no supported outline")?;
            match (key, value) {
                (OutlineEnabled, Bool(v)) => style.enabled = v,
                (OutlineWidth, Number(v)) => style.width = v,
                (OutlineRed, Number(v)) => style.color[0] = v,
                (OutlineGreen, Number(v)) => style.color[1] = v,
                (OutlineBlue, Number(v)) => style.color[2] = v,
                (OutlinePixelated, Bool(v)) => style.pixelated = v,
                (OutlineOnHover, Bool(v)) => style.on_hover = v,
                _ => return Err("incorrect outline property type"),
            }
            if !style.is_valid() {
                return Err("outline width must be 1–8 and linear RGB must be 0–1");
            }
            self.outline = Some(style);
            return Ok(());
        }
        let Vector3(vector) = value else {
            return Err("expected a vector3");
        };
        if !vector.iter().all(|v| v.is_finite()) {
            return Err("transform must be finite");
        }
        match key {
            Translation if vector.iter().all(|v| (-100.0..=100.0).contains(v)) => {
                self.translation = vector
            }
            Translation => return Err("script movement coordinates must be within ±100"),
            Scale
                if vector
                    .iter()
                    .zip(self.scale)
                    .all(|(&next, old)| next.is_normal() && next.signum() == old.signum()) =>
            {
                self.scale = vector
            }
            Scale => {
                return Err(
                    "scale must stay nonzero and preserve each axis sign during interpolation",
                );
            }
            RotationDegrees if self.rotation_driven => {
                return Err("spin drives this entity's rotation");
            }
            RotationDegrees => {
                let [x, y, z] = vector.map(|v| v.rem_euclid(360.0).to_radians());
                self.rotation = Quat::from_euler(EulerRot::XYZ, x, y, z);
            }
            _ => unreachable!("outline handled above"),
        }
        Ok(())
    }
}
