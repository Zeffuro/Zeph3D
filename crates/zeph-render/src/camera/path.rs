use anyhow::{Context, Result, ensure};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::{CameraPose, EditorCamera, MAX_DISTANCE, MIN_ORTHOGRAPHIC_HEIGHT, Mount};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CameraPath {
    pub keys: Vec<CameraKey>,
    #[serde(default)]
    pub repeat: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CameraKey {
    pub time: f32,
    pub pose: CameraPose,
    pub interpolation: CameraInterpolation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraInterpolation {
    Hold,
    Linear,
    Smooth,
}

impl CameraPath {
    pub const MAX_KEYS: usize = 256;
    pub const MAX_SECONDS: f32 = 3600.0;

    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=Self::MAX_KEYS).contains(&self.keys.len()),
            "A camera path requires 1 to {} keys",
            Self::MAX_KEYS
        );
        ensure!(
            self.keys[0].time == 0.0,
            "The first camera key must be at zero seconds"
        );
        let mut previous: Option<&CameraKey> = None;
        for (index, key) in self.keys.iter().enumerate() {
            ensure!(
                (0.0..=Self::MAX_SECONDS).contains(&key.time),
                "Camera key {} must be between zero and {} seconds",
                index + 1,
                Self::MAX_SECONDS
            );
            let camera = EditorCamera::from_pose(key.pose)
                .with_context(|| format!("Invalid pose for camera key {}", index + 1))?;
            let eye = Vec3::from_array(camera.eye());
            ensure!(
                eye.is_finite() && eye.abs().max_element() <= MAX_DISTANCE,
                "Camera key {} eye exceeds the supported coordinate range",
                index + 1
            );
            if let Some(previous) = previous {
                ensure!(key.time > previous.time, "Camera key times must increase");
                ensure!(
                    previous.pose.projection == key.pose.projection
                        || previous.interpolation == CameraInterpolation::Hold,
                    "A projection change needs Hold on the preceding camera key"
                );
            }
            previous = Some(key);
        }
        Ok(())
    }

    pub fn sample(&self, seconds: f64) -> Result<EditorCamera> {
        ensure!(seconds.is_finite(), "Camera path time must be finite");
        self.validate()?;
        self.sample_validated(seconds)
    }

    pub(crate) fn sample_validated(&self, seconds: f64) -> Result<EditorCamera> {
        let (time, _) = self.path_time(seconds);
        let after = self.keys.partition_point(|key| f64::from(key.time) <= time);
        let left = self.keys[after - 1];
        let start = EditorCamera::authored(left.pose);
        if time == f64::from(left.time) || left.interpolation == CameraInterpolation::Hold {
            return Ok(start);
        }
        let right = self.keys[after];
        let end = EditorCamera::authored(right.pose);
        let elapsed = time - f64::from(left.time);
        let span = f64::from(right.time) - f64::from(left.time);
        let phase = elapsed / span;
        let phase = match left.interpolation {
            CameraInterpolation::Smooth => {
                phase * phase * phase * (phase * (phase * 6.0 - 15.0) + 10.0)
            }
            _ => phase,
        };
        let phase = phase.clamp(0.0, 1.0);
        let eye = Vec3::from_array(start.eye())
            .as_dvec3()
            .lerp(Vec3::from_array(end.eye()).as_dvec3(), phase)
            .as_vec3();
        let rotation = start
            .rotation()
            .normalize()
            .slerp(end.rotation().normalize(), phase as f32)
            .normalize();
        let lens = blend_lens(start, end, phase);
        EditorCamera::authored(lens).with_mount_pose(eye, rotation)
    }

    pub(crate) fn cut_marker(&self, seconds: f64) -> (u64, usize) {
        let (time, cycle) = self.path_time(seconds);
        let after = self.keys.partition_point(|key| f64::from(key.time) <= time);
        let cut = self.keys[..after.saturating_sub(1)]
            .iter()
            .rposition(|key| key.interpolation == CameraInterpolation::Hold)
            .map_or(0, |index| index + 1);
        (cycle, cut)
    }

    fn path_time(&self, seconds: f64) -> (f64, u64) {
        let duration = f64::from(self.keys[self.keys.len() - 1].time);
        let seconds = seconds.max(0.0);
        if self.repeat && duration > 0.0 {
            (
                seconds.rem_euclid(duration),
                seconds.div_euclid(duration) as u64,
            )
        } else {
            (seconds.min(duration), 0)
        }
    }
}

impl EditorCamera {
    pub(crate) fn with_mount_pose(mut self, eye: Vec3, rotation: Quat) -> Result<Self> {
        ensure!(
            eye.abs().max_element() <= MAX_DISTANCE && eye.is_finite() && rotation.is_normalized(),
            "Invalid mounted camera transform"
        );
        let (yaw, pitch, roll) = rotation.to_euler(EulerRot::YXZ);
        self.camera.yaw = yaw;
        self.camera.pitch = pitch;
        self.camera.roll = roll;
        self.camera.mount = Some(Mount { eye, rotation });
        self.target = eye - self.eye_offset();
        Ok(self)
    }
}

fn blend_lens(start: EditorCamera, end: EditorCamera, phase: f64) -> CameraPose {
    let left = start.pose();
    let right = end.pose();
    let blend =
        |from: f32, to: f32| (f64::from(from) + (f64::from(to) - f64::from(from)) * phase) as f32;
    // Implicit lenses are aspect-dependent. Use the landscape lens for a mixed segment.
    let fov_y_degrees = if left.fov_y_degrees.is_some() || right.fov_y_degrees.is_some() {
        let fov =
            |camera: EditorCamera| (2.0 * camera.camera.vertical_tangent(1.0).atan()).to_degrees();
        Some(blend(
            left.fov_y_degrees.unwrap_or_else(|| fov(start)),
            right.fov_y_degrees.unwrap_or_else(|| fov(end)),
        ))
    } else {
        None
    };
    let orthographic_height =
        if left.orthographic_height.is_some() || right.orthographic_height.is_some() {
            let height = |camera: EditorCamera| {
                (2.0 * camera
                    .camera
                    .orthographic_half_height(camera.camera.vertical_tangent(1.0)))
                .clamp(MIN_ORTHOGRAPHIC_HEIGHT, MAX_DISTANCE)
            };
            Some(blend(height(start), height(end)))
        } else {
            None
        };
    CameraPose {
        distance: blend(left.distance, right.distance),
        orthographic_depth: blend(left.orthographic_depth, right.orthographic_depth),
        fov_y_degrees,
        orthographic_height,
        ..left
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EditorProjection;

    fn key(time: f32, x: f32, interpolation: CameraInterpolation) -> CameraKey {
        CameraKey {
            time,
            interpolation,
            pose: CameraPose {
                target: [x, 0.0, -4.0],
                yaw: 0.0,
                pitch: 0.0,
                roll: 0.0,
                distance: 4.0,
                projection: EditorProjection::Perspective,
                orthographic_depth: 0.0,
                fov_y_degrees: None,
                orthographic_height: None,
            },
        }
    }

    #[test]
    fn camera_path_samples_outgoing_interpolation_and_exact_keys() -> Result<()> {
        use CameraInterpolation::{Hold, Linear, Smooth};
        let mut path = CameraPath {
            keys: vec![
                key(0.0, 0.0, Hold),
                key(1.0, 8.0, Linear),
                key(2.0, 16.0, Smooth),
                key(3.0, 24.0, Hold),
            ],
            repeat: false,
        };
        assert_eq!(path.sample(-1.0)?.eye()[0], 0.0);
        assert_eq!(path.sample(0.999)?.eye()[0], 0.0);
        assert_eq!(path.sample(1.0)?.pose(), path.keys[1].pose);
        assert_eq!(path.sample(1.25)?.eye()[0], 10.0);
        assert_eq!(path.sample(2.25)?.eye()[0], 16.828_125);
        assert_eq!(path.sample(3.0)?.pose(), path.keys[3].pose);
        assert_eq!(path.sample(99.0)?.eye()[0], 24.0);
        path.repeat = true;
        assert_eq!(path.sample(3.0)?.pose(), path.keys[0].pose);
        assert_eq!(path.sample(4.25)?.eye(), path.sample(1.25)?.eye());
        path.keys.truncate(1);
        assert_eq!(path.sample(f64::MAX)?.pose(), path.keys[0].pose);
        Ok(())
    }

    #[test]
    fn camera_path_blends_eye_shortest_rotation_and_lens() -> Result<()> {
        use CameraInterpolation::Linear;
        let mut start = key(0.0, 0.0, Linear);
        let mut end = key(1.0, 10.0, Linear);
        start.pose.yaw = 179.0_f32.to_radians();
        end.pose.yaw = -179.0_f32.to_radians();
        start.pose.roll = 0.2;
        end.pose.roll = 0.6;
        start.pose.fov_y_degrees = Some(30.0);
        end.pose.fov_y_degrees = Some(70.0);
        start.pose.orthographic_height = Some(4.0);
        end.pose.orthographic_height = Some(12.0);
        end.pose.distance = 6.0;
        let path = CameraPath {
            keys: vec![start, end],
            repeat: false,
        };
        let camera = path.sample(0.5)?;
        let left = Vec3::from_array(path.sample(0.0)?.eye());
        let right = Vec3::from_array(path.sample(1.0)?.eye());
        assert!(Vec3::from_array(camera.eye()).abs_diff_eq(left.lerp(right, 0.5), 1.0e-5));
        assert!((camera.rotation() * Vec3::Z).abs_diff_eq(-Vec3::Z, 0.005));
        assert!((camera.pose().roll - 0.4).abs() < 0.005);
        assert_eq!(camera.distance(), 5.0);
        assert_eq!(camera.pose().fov_y_degrees, Some(50.0));
        assert_eq!(camera.pose().orthographic_height, Some(8.0));
        Ok(())
    }

    #[test]
    fn camera_path_blends_implicit_orthographic_lenses() -> Result<()> {
        use CameraInterpolation::Linear;
        let mut start = key(0.0, 0.0, Linear);
        start.pose.projection = EditorProjection::Orthographic;
        let mut end = CameraKey { time: 1.0, ..start };
        end.pose.orthographic_height = Some(8.0);
        end.pose.fov_y_degrees = Some(70.0);
        let path = CameraPath {
            keys: vec![start, end],
            repeat: false,
        };
        let extent = zeph_rhi::Extent {
            width: 640,
            height: 360,
        };
        let height = |seconds| {
            let corners = path.sample(seconds)?.guide_corners(extent, 1.0)?;
            Ok::<_, anyhow::Error>(corners[2][1] - corners[1][1])
        };
        assert_eq!(path.sample(0.0)?.pose(), start.pose);
        assert_eq!(path.sample(1.0)?.pose(), end.pose);
        assert!((height(0.5)? - f32::midpoint(height(0.0)?, height(1.0)?)).abs() < 1.0e-5);
        Ok(())
    }

    #[test]
    fn camera_path_rejects_bad_times_poses_and_projection_blends() -> Result<()> {
        use CameraInterpolation::{Hold, Linear};
        let keys = vec![key(0.0, 0.0, Linear), key(1.0, 10.0, Linear)];
        let mut path = CameraPath {
            keys: keys.clone(),
            repeat: false,
        };
        assert!(path.sample(f64::NAN).is_err());
        assert!(path.sample(f64::INFINITY).is_err());
        for invalid in [0.0, -1.0, f32::NAN, CameraPath::MAX_SECONDS + 1.0] {
            path.keys[1].time = invalid;
            assert!(path.sample(0.0).is_err());
        }
        path.keys = keys.clone();
        path.keys[0].time = 0.5;
        assert!(path.validate().is_err());
        path.keys = keys.clone();
        path.keys[1].pose.roll = f32::INFINITY;
        assert!(path.validate().is_err());
        path.keys = keys.clone();
        path.keys.push(key(0.5, 1.0, Hold));
        assert!(path.validate().is_err());
        path.keys = keys;
        path.keys[1].pose.projection = EditorProjection::Orthographic;
        assert!(path.validate().is_err());
        path.keys[0].interpolation = Hold;
        assert_eq!(
            path.sample(0.999)?.projection(),
            EditorProjection::Perspective
        );
        assert_eq!(
            path.sample(1.0)?.projection(),
            EditorProjection::Orthographic
        );
        path.keys.resize(CameraPath::MAX_KEYS + 1, path.keys[1]);
        assert!(path.validate().is_err());
        path.keys.clear();
        assert!(path.validate().is_err());
        Ok(())
    }
}
