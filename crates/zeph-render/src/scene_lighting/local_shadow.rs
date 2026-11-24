use glam::{Mat4, Vec3, Vec4};
use zeph_rhi::{LOCAL_SHADOW_TILE_SIZE, LocalLightUniform, LocalShadowUniform};

use super::LocalLight;

const POINT_FACES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::Y),
    (Vec3::NEG_X, Vec3::Y),
    (Vec3::Y, Vec3::NEG_Z),
    (Vec3::NEG_Y, Vec3::Z),
    (Vec3::Z, Vec3::Y),
    (Vec3::NEG_Z, Vec3::Y),
];

impl LocalLight {
    pub fn shadow_face_count(&self) -> usize {
        if self.enabled && self.casts_shadows && self.intensity > 0.0 {
            if self.spot.is_some() {
                1
            } else {
                POINT_FACES.len()
            }
        } else {
            0
        }
    }
}

pub(super) fn append(
    light: &LocalLight,
    uniform: &mut LocalLightUniform,
    atlas: &mut LocalShadowUniform,
) {
    let first = atlas.counts[0] as usize;
    uniform.cone[2] = (first + 1) as f32;
    let [x, y, z, range] = uniform.position_range;
    let position = Vec3::new(x, y, z);
    if let Some(spot) = &light.spot {
        let [x, y, z, _] = uniform.direction_inner_cos;
        let direction = Vec3::new(x, y, z);
        let up = if direction.y.abs() >= 0.95 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        let tangent = f64::from(spot.outer_degrees).to_radians().tan() as f32;
        atlas.matrices[first] = (projection(tangent, range)
            * Mat4::look_to_rh(position, direction, up))
        .to_cols_array_2d();
    } else {
        let clip = projection(1.0, range);
        for (face, (direction, up)) in POINT_FACES.into_iter().enumerate() {
            atlas.matrices[first + face] =
                (clip * Mat4::look_to_rh(position, direction, up)).to_cols_array_2d();
        }
    }
    atlas.counts[0] += light.shadow_face_count() as u32;
}

fn projection(tangent: f32, far: f32) -> Mat4 {
    let near = (0.01 * far).clamp(0.001, 0.05);
    let depth = near / (far - near);
    // Leave two texels on each side so point-face ties retain their filter footprint.
    let guard = (LOCAL_SHADOW_TILE_SIZE - 4) as f32 / LOCAL_SHADOW_TILE_SIZE as f32;
    let scale = guard / tangent;
    Mat4::from_cols(
        Vec4::new(scale, 0.0, 0.0, 0.0),
        Vec4::new(0.0, scale, 0.0, 0.0),
        Vec4::new(0.0, 0.0, depth, -1.0),
        Vec4::new(0.0, 0.0, depth * far, 0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SpotCone;

    fn light() -> LocalLight {
        LocalLight {
            name: "Point".into(),
            attached_to: None,
            position: [1.5, 0.65, -2.0],
            color: [1.0; 3],
            intensity: 1.0,
            range: 8.0,
            enabled: true,
            casts_shadows: true,
            spot: None,
        }
    }

    #[test]
    fn point_faces_cover_axes_and_keep_filter_space_at_cube_seams() {
        let point = light();
        let mut atlas = LocalShadowUniform::default();
        let mut uniform = point.uniform();
        append(&point, &mut uniform, &mut atlas);
        assert_eq!(atlas.counts[0], 6);
        assert_eq!(uniform.cone[2], 1.0);
        let origin = Vec3::from_array(point.position);
        for (face, (axis, up)) in POINT_FACES.iter().copied().enumerate() {
            let matrix = Mat4::from_cols_array_2d(&atlas.matrices[face]);
            let project = |ray: Vec3| {
                let clip = matrix * (origin + ray).extend(1.0);
                clip.truncate() / clip.w
            };
            let near = project(axis * 0.05);
            assert!((near - Vec3::Z).abs().max_element() < 5e-6);
            assert!(project(axis * 8.0).abs().max_element() < 1e-6);
            let edge = project(axis + up);
            assert!((edge.y - (508.0 / 512.0)).abs() < 5e-6);
            assert!((0.0..1.0).contains(&edge.z));
        }
    }

    #[test]
    fn shadow_face_budget_counts_only_submitted_lights() -> anyhow::Result<()> {
        let mut lights = vec![light()];
        let spot = SpotCone {
            direction: [0.0, 1.0, 0.0],
            inner_degrees: 12.0,
            outer_degrees: 35.0,
        };
        for name in ["First spot", "Second spot", "Third spot"] {
            lights.push(LocalLight {
                name: name.into(),
                spot: Some(spot.clone()),
                ..light()
            });
        }
        assert!(super::super::validate_local_lights(&lights).is_err());
        lights[3].intensity = 0.0;
        super::super::validate_local_lights(&lights)?;
        let mut atlas = LocalShadowUniform::default();
        for light in &lights[..3] {
            append(light, &mut light.uniform(), &mut atlas);
        }
        assert_eq!(atlas.counts[0], 8);
        let star = Mat4::from_cols_array_2d(&atlas.matrices[7]);
        let center = star * (Vec3::from_array(lights[2].position) + Vec3::Y).extend(1.0);
        assert!(center.x.abs().max(center.y.abs()) < 1e-5 && center.w > 0.0);
        Ok(())
    }
}
