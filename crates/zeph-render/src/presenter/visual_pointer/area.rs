use glam::{DMat4, DVec3, Mat4};
use zeph_rhi::Extent;
use zeph_scene::PointerArea;

use crate::picking::{cursor_ndc, unproject};

pub(super) struct Ray {
    near: DVec3,
    direction: DVec3,
    clip: DMat4,
}

impl Ray {
    pub(super) fn from_pointer(extent: Extent, cursor: [f64; 2], clip: Mat4) -> Option<Self> {
        let point = cursor_ndc(extent, cursor)?;
        let clip = clip.as_dmat4();
        let inverse = clip.inverse();
        let near = unproject(inverse, point, 1.0)?;
        let direction = (unproject(inverse, point, 0.5)? - near).try_normalize()?;
        Some(Self {
            near,
            direction,
            clip,
        })
    }

    pub(super) fn depth(&self, world: Mat4, shape: PointerArea) -> Option<f32> {
        let inverse = world.as_dmat4().inverse();
        let near = inverse.transform_point3(self.near);
        let direction = inverse.transform_vector3(self.direction);
        if !near.is_finite() || !direction.is_finite() {
            return None;
        }
        let distance = match shape {
            PointerArea::Rectangle { half_size } => {
                let distance = -near.z / direction.z;
                let point = near + direction * distance;
                (distance.is_finite()
                    && distance >= 0.0
                    && point.truncate().abs().cmple(half_size.as_dvec2()).all())
                .then_some(distance)?
            }
            PointerArea::Box { half_size } => box_entry(near, direction, half_size.as_dvec3())?,
        };
        let clip = self.clip * (self.near + self.direction * distance).extend(1.0);
        let depth = clip.z / clip.w;
        (clip.w > 0.0 && (0.0..=1.0 + 1e-9).contains(&depth)).then_some(depth.min(1.0) as f32)
    }
}

fn box_entry(near: DVec3, direction: DVec3, half: DVec3) -> Option<f64> {
    let mut entry: f64 = 0.0;
    let mut exit = f64::INFINITY;
    for axis in 0..3 {
        let origin = near[axis];
        let direction = direction[axis];
        let half = half[axis];
        if direction == 0.0 {
            if origin.abs() > half {
                return None;
            }
        } else {
            let left = (-half - origin) / direction;
            let right = (half - origin) / direction;
            entry = entry.max(left.min(right));
            exit = exit.min(left.max(right));
        }
    }
    (entry <= exit && entry.is_finite()).then_some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, Vec2, Vec3};

    #[test]
    fn pointer_area_ray_respects_local_shape_and_camera_depth() {
        let extent = Extent {
            width: 100,
            height: 100,
        };
        let center = Ray::from_pointer(extent, [50.0, 50.0], Mat4::IDENTITY).unwrap();
        let rect = PointerArea::Rectangle {
            half_size: Vec2::new(0.1, 0.4),
        };
        let bx = PointerArea::Box {
            half_size: Vec3::new(0.1, 0.4, 0.1),
        };
        let pose = Mat4::from_translation(Vec3::new(0.0, 0.0, 0.5));
        assert_eq!(center.depth(pose, rect), Some(0.5));
        assert!((center.depth(pose, bx).unwrap() - 0.6).abs() < 1e-6);
        let offset = Ray::from_pointer(extent, [65.0, 50.0], Mat4::IDENTITY).unwrap();
        assert_eq!(offset.depth(pose, rect), None);
        let rotated = pose * Mat4::from_quat(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
        assert_eq!(offset.depth(rotated, rect), Some(0.5));
        assert_eq!(center.depth(pose * Mat4::from_scale(Vec3::ZERO), bx), None);
        let behind = Mat4::from_translation(Vec3::new(0.0, 0.0, -0.5));
        assert_eq!(center.depth(behind, bx), None);
        let across_near = Mat4::from_translation(Vec3::Z);
        assert_eq!(center.depth(across_near, bx), Some(1.0));
        assert!(Ray::from_pointer(extent, [100.0, 50.0], Mat4::IDENTITY).is_none());
    }
}
