use std::{fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use zeph_render::{CameraPose, EditorCamera, EditorProjection, Scene};

const MAX_BYTES: u64 = 64 * 1024;
const MAX_TICK: u32 = 3600;

pub(super) struct CameraPath {
    poses: Vec<EditorCamera>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathDocument {
    version: u32,
    fov_y_degrees: f32,
    far: Option<f32>,
    keys: Vec<Key>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    tick: u32,
    eye: [f32; 3],
    target: [f32; 3],
}

impl CameraPath {
    pub fn load(path: &Path, scene: &Scene) -> Result<Self> {
        ensure!(
            EditorCamera::supports_scene(scene),
            "camera paths require a 3D scene"
        );
        let load = || {
            let mut document = Vec::new();
            File::open(path)?
                .take(MAX_BYTES + 1)
                .read_to_end(&mut document)?;
            ensure!(
                document.len() as u64 <= MAX_BYTES,
                "camera path exceeds 64 KiB"
            );
            Self::decode(&document)
        };
        load().with_context(|| format!("load camera path {}", path.display()))
    }

    fn decode(document: &[u8]) -> Result<Self> {
        let route: PathDocument = serde_json::from_slice(document)?;
        ensure!(route.version == 1, "unsupported camera path version");
        ensure!(
            (2..=64).contains(&route.keys.len())
                && route.keys[0].tick == 0
                && route.keys.last().is_some_and(|key| key.tick <= MAX_TICK)
                && route
                    .keys
                    .windows(2)
                    .all(|pair| pair[0].tick < pair[1].tick),
            "use 2 to 64 camera keys with increasing ticks starting at 0 and ending by {MAX_TICK}"
        );
        let final_tick = route.keys.last().unwrap().tick;
        let poses = (0..=final_tick)
            .map(|tick| {
                route
                    .camera(tick)
                    .with_context(|| format!("camera path tick {tick}"))
            })
            .collect::<Result<_>>()?;
        Ok(Self { poses })
    }

    pub fn frame_count(&self) -> u32 {
        self.poses.len() as u32
    }

    pub fn pose(&self, tick: u32) -> &EditorCamera {
        &self.poses[tick as usize]
    }
}

impl PathDocument {
    fn camera(&self, tick: u32) -> Result<EditorCamera> {
        let right = self.keys.partition_point(|key| key.tick <= tick);
        let left = (right - 1).min(self.keys.len() - 2);
        let eye = self.interpolate(left, tick, |key| key.eye);
        let target = self.interpolate(left, tick, |key| key.target);
        let [x, y, z] = std::array::from_fn(|axis| eye[axis] - target[axis]);
        let flat = x.hypot(z);
        let distance = flat.hypot(y);
        let camera = EditorCamera::from_pose(CameraPose {
            target,
            yaw: x.atan2(z),
            pitch: -y.atan2(flat),
            roll: 0.0,
            distance,
            projection: EditorProjection::Perspective,
            orthographic_depth: 0.0,
            fov_y_degrees: Some(self.fov_y_degrees),
            orthographic_height: None,
        })?;
        self.far
            .map_or(Ok(camera), |far| camera.with_perspective_far(far))
    }

    fn interpolate(&self, left: usize, tick: u32, position: impl Fn(&Key) -> [f32; 3]) -> [f32; 3] {
        let a = &self.keys[left];
        let b = &self.keys[left + 1];
        if tick == b.tick {
            return position(b);
        }
        let interval = (b.tick - a.tick) as f32;
        let t = (tick - a.tick) as f32 / interval;
        let t2 = t * t;
        let t3 = t2 * t;
        let p = position(a);
        let q = position(b);
        let tangent = |index: usize| {
            if index == 0 || index + 1 == self.keys.len() {
                return [0.0; 3];
            }
            let before = &self.keys[index - 1];
            let after = &self.keys[index + 1];
            let width = (after.tick - before.tick) as f32;
            let start = position(before);
            let end = position(after);
            let current = position(&self.keys[index]);
            if start == current || end == current {
                return [0.0; 3];
            }
            std::array::from_fn(|axis| (end[axis] - start[axis]) * (interval / width))
        };
        let da = tangent(left);
        let db = tangent(left + 1);
        std::array::from_fn(|axis| {
            p[axis]
                + (-2.0 * t3 + 3.0 * t2) * (q[axis] - p[axis])
                + (t3 - 2.0 * t2 + t) * da[axis]
                + (t3 - t2) * db[axis]
        })
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;
    use crate::args::{Args, Capture};

    #[test]
    fn passage_playback_tracks_the_same_route_as_both_lighting_captures() -> Result<()> {
        let day: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../projects/showcase/scenes/passage-day.json"
        ))?;
        let night: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../projects/showcase/scenes/passage-night.json"
        ))?;
        assert_eq!(day["geometry"], night["geometry"]);
        assert_eq!(day["cameras"], night["cameras"]);
        assert_eq!(day["hdr"]["exposure_ev"], night["hdr"]["exposure_ev"]);
        let cameras: zeph_render::SceneCameras = serde_json::from_value(day["cameras"].clone())?;
        let active = cameras.play.as_deref().context("missing play camera")?;
        let Some(zeph_render::CameraMotion::Path(tour)) = cameras.motion(active) else {
            anyhow::bail!("the passage should play its camera path");
        };
        let capture = CameraPath::decode(include_bytes!(
            "../../../projects/showcase/cameras/meridian-passage.json"
        ))?;
        for (tick, id) in [
            (0, "approach"),
            (120, "entry"),
            (180, "hall"),
            (240, "exit"),
            (330, "court"),
        ] {
            let view = cameras.find(id).context("missing passage view")?;
            assert_eq!(tour.sample(f64::from(tick) / 60.0)?.pose(), view.pose);
        }
        assert_eq!(capture.frame_count(), 331);
        for tick in 0..capture.frame_count() {
            let a = tour.sample(f64::from(tick) / 60.0)?;
            let b = capture.pose(tick);
            assert_eq!(a.pose().fov_y_degrees, b.pose().fov_y_degrees);
            // Play interpolates authored poses, while capture follows a cubic eye and target.
            for (p, q) in a.eye().into_iter().zip(b.eye()) {
                assert!((p - q).abs() < 0.05, "camera drift at tick {tick}");
            }
            assert!((a.pose().yaw - b.pose().yaw).abs() < 0.005);
            assert!((a.pose().pitch - b.pose().pitch).abs() < 0.005);
        }
        Ok(())
    }

    #[test]
    fn path_passes_through_keys_and_keeps_velocity_continuous_across_unequal_intervals()
    -> Result<()> {
        let document = br#"{"version":1,"fov_y_degrees":55,"keys":[
            {"tick":0,"eye":[0,1,6],"target":[0,1,0]},
            {"tick":120,"eye":[6,2,6],"target":[6,2,0]},
            {"tick":380,"eye":[14,4,6],"target":[14,4,0]}
        ]}"#;
        let path = CameraPath::decode(document)?;
        assert_eq!(path.frame_count(), 381);
        assert_eq!(path.pose(0).eye(), [0.0, 1.0, 6.0]);
        assert_eq!(path.pose(120).target(), [6.0, 2.0, 0.0]);
        assert_eq!(path.pose(380).target(), [14.0, 4.0, 0.0]);
        let x = |tick| path.pose(tick).target()[0];
        assert!(((x(120) - x(119)) - (x(121) - x(120))).abs() < 0.002);
        assert!(x(1).abs() < 0.002);
        assert_eq!(path.pose(120).pose().fov_y_degrees, Some(55.0));
        Ok(())
    }

    #[test]
    fn sequence_requires_a_path_and_owns_the_capture_clock() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let args = parse(&[
            "--capture-sequence",
            "tour",
            "--camera-path",
            "path.json",
            "--aa",
            "taa",
        ])?
        .unwrap();
        assert!(matches!(args.capture, Some(Capture::Sequence(_))));
        assert_eq!(args.camera_path.as_deref(), Some(Path::new("path.json")));
        assert!(parse(&["--capture-sequence", "tour"]).is_err());
        assert!(
            parse(&[
                "--capture-sequence",
                "tour",
                "--camera-path",
                "path.json",
                "--capture-tick",
                "30",
            ])
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn rejects_a_path_whose_eye_crosses_its_target_between_keys() {
        let document = br#"{"version":1,"fov_y_degrees":55,"keys":[
            {"tick":0,"eye":[0,0,6],"target":[0,0,0]},
            {"tick":120,"eye":[0,0,-6],"target":[0,0,0]}
        ]}"#;
        assert!(CameraPath::decode(document).is_err());
    }

    #[test]
    fn a_held_camera_pose_is_exact_at_every_tick() -> Result<()> {
        let document = br#"{"version":1,"fov_y_degrees":55,"keys":[
            {"tick":0,"eye":[3.6,1.9,21.5],"target":[-1.2,2.6,-8.0]},
            {"tick":74,"eye":[3.6,1.9,21.5],"target":[-1.2,2.6,-8.0]},
            {"tick":300,"eye":[0.0,1.75,11.6],"target":[-1.6,2.8,-8.0]}
        ]}"#;
        let path = CameraPath::decode(document)?;
        assert!((0..=74).all(|tick| path.pose(tick).pose() == path.pose(0).pose()));
        assert_ne!(path.pose(300).pose(), path.pose(74).pose());
        Ok(())
    }

    #[test]
    fn camera_path_overrides_a_gameplay_camera_for_profiling() -> Result<()> {
        let project = zeph_render::Project::read_manifest(
            include_bytes!("../../../projects/showcase/waystation.project.json").as_slice(),
        )?;
        let scene = &project.scenes[project.scene_index(Some("waystation"))?];
        assert!(scene.character().is_some());
        let mut path = tempfile::NamedTempFile::new()?;
        std::io::Write::write_all(
            &mut path,
            br#"{"version":1,"fov_y_degrees":55,"keys":[
            {"tick":0,"eye":[0,1.5,2],"target":[0,1.5,-2]},
            {"tick":5,"eye":[0,1.5,2],"target":[0,1.5,-2]}
        ]}"#,
        )?;
        let path = CameraPath::load(path.path(), scene)?;
        assert_eq!(path.frame_count(), 6);
        assert_eq!(path.pose(3).eye(), [0.0, 1.5, 2.0]);
        Ok(())
    }
}
