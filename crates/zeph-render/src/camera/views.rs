use std::{collections::HashSet, f32::consts::FRAC_PI_2};

use anyhow::{Result, ensure};
use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::{Camera, EditorCamera, EditorProjection, MAX_DISTANCE, MIN_DISTANCE};
use crate::{Projection, Scene};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraDisplay {
    #[default]
    Scene,
    AsciiColor,
    AsciiDepth,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CameraPose {
    pub target: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub projection: EditorProjection,
    pub orthographic_depth: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fov_y_degrees: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SceneCamera {
    pub id: String,
    pub name: String,
    pub pose: CameraPose,
    #[serde(default)]
    pub display: CameraDisplay,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SceneCameras {
    pub views: Vec<SceneCamera>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play: Option<String>,
}

impl SceneCameras {
    pub const MAX_VIEWS: usize = 16;

    pub fn is_empty(&self) -> bool {
        self.views.is_empty() && self.play.is_none()
    }

    pub fn find(&self, id: &str) -> Option<&SceneCamera> {
        self.views.iter().find(|view| view.id == id)
    }

    pub(crate) fn validate(&self, scene: &Scene) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        ensure!(
            scene.supports_authored_cameras(),
            "Scene cameras require a 3D scene with a static camera"
        );
        ensure!(
            self.views.len() <= Self::MAX_VIEWS,
            "A scene can have at most {} cameras",
            Self::MAX_VIEWS
        );
        let mut ids = HashSet::with_capacity(self.views.len());
        for view in &self.views {
            crate::validate_scene_id(&view.id)?;
            ensure!(
                view.id.len() <= 64 && ids.insert(view.id.as_str()),
                "Camera IDs must be unique and at most 64 bytes"
            );
            ensure!(
                !view.name.trim().is_empty()
                    && view.name.len() <= 120
                    && !view.name.chars().any(char::is_control),
                "Enter a camera name up to 120 bytes"
            );
            view.pose.validate()?;
        }
        ensure!(
            self.play.as_deref().is_none_or(|id| ids.contains(id)),
            "Play camera must refer to a camera in the scene"
        );
        Ok(())
    }
}

impl CameraPose {
    fn validate(self) -> Result<()> {
        ensure!(
            self.target
                .iter()
                .all(|value| (-MAX_DISTANCE..=MAX_DISTANCE).contains(value))
                && self.yaw.is_finite()
                && (-FRAC_PI_2..=FRAC_PI_2).contains(&self.pitch)
                && (MIN_DISTANCE..=MAX_DISTANCE).contains(&self.distance)
                && (0.0..=MAX_DISTANCE).contains(&self.orthographic_depth)
                && self
                    .fov_y_degrees
                    .is_none_or(|fov| (5.0..=150.0).contains(&fov)),
            "Invalid scene camera pose"
        );
        Ok(())
    }
}

impl EditorCamera {
    pub fn pose(self) -> CameraPose {
        CameraPose {
            target: self.target(),
            yaw: self.yaw(),
            pitch: self.pitch(),
            distance: self.distance(),
            projection: self.projection(),
            orthographic_depth: self.orthographic_depth,
            fov_y_degrees: self.camera.fov_y_degrees,
        }
    }

    pub fn from_pose(pose: CameraPose) -> Result<Self> {
        pose.validate()?;
        Ok(Self::authored(pose))
    }

    pub(crate) fn authored(pose: CameraPose) -> Self {
        let target = Vec3::from_array(pose.target);
        Self {
            camera: Camera {
                target,
                yaw: pose.yaw,
                pitch: pose.pitch,
                distance: pose.distance,
                framing_radius: pose.orthographic_depth,
                fov_y_degrees: pose.fov_y_degrees,
                projection: match pose.projection {
                    EditorProjection::Perspective => Projection::Perspective,
                    EditorProjection::Orthographic => Projection::Isometric,
                },
            },
            target,
            orthographic_depth: pose.orthographic_depth,
            perspective_far: None,
        }
    }
}

impl Scene {
    pub fn supports_authored_cameras(&self) -> bool {
        EditorCamera::supports_scene(self)
            && self.character().is_none()
            && self.navigation().is_none()
            && self.duel().is_none()
    }

    pub(crate) fn play_camera(&self) -> Option<EditorCamera> {
        let view = self.cameras.find(self.cameras.play.as_deref()?)?;
        Some(EditorCamera::authored(view.pose))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Project, SceneRenderer,
        editing::{EditCommand, EditSession},
    };

    #[test]
    fn authored_camera_cuts_are_validated_undoable_and_used_by_default_play() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Camera test","default_scene":"room",
            "scenes":[{"id":"room","title":"Room","background":[0,0,0],
                "geometry":{"type":"entities","entities":[{"id":"cube","name":"Cube","visual":{"type":"cube"}}]}}]
        }"#;
        let mut session = EditSession::read_manifest(manifest.as_slice())?;
        let scene = &session.project().scenes[0];
        let near = EditorCamera::for_scene(scene).pose();
        let far = CameraPose {
            yaw: 0.6,
            distance: 7.5,
            ..near
        };
        let mut cameras = SceneCameras {
            views: vec![
                SceneCamera {
                    id: "near".into(),
                    name: "Near".into(),
                    pose: near,
                    display: CameraDisplay::Scene,
                },
                SceneCamera {
                    id: "far".into(),
                    name: "Far".into(),
                    pose: far,
                    display: CameraDisplay::AsciiDepth,
                },
            ],
            play: Some("far".into()),
        };
        let set = |cameras: SceneCameras| EditCommand::SetSceneCameras {
            scene: "room".into(),
            cameras,
        };
        session.execute(set(cameras.clone()))?;
        let bytes = session.manifest_json()?;
        let reopened = Project::read_manifest(bytes.as_slice())?;
        assert_eq!(reopened.scenes[0].cameras, cameras);
        let extent = zeph_rhi::Extent {
            width: 640,
            height: 360,
        };
        let mut play = SceneRenderer::new(&reopened, 0)?;
        let mut preview = SceneRenderer::new(&reopened, 0)?;
        let time = std::time::Duration::ZERO;
        let game = play.frame(&reopened, extent, time)?;
        let explicit = preview.frame_at_current_pose_with_camera(
            &reopened,
            extent,
            time,
            &EditorCamera::from_pose(far)?,
        )?;
        assert_eq!(game.vertices.len(), explicit.vertices.len());
        assert!(
            game.vertices
                .iter()
                .zip(explicit.vertices)
                .all(|(a, b)| a.clip_position == b.clip_position)
        );
        let before = session.revision();
        cameras.play = Some("missing".into());
        assert!(session.execute(set(cameras.clone())).is_err());
        cameras.play = None;
        cameras.views[0].pose.distance = 0.0;
        assert!(session.execute(set(cameras)).is_err());
        assert_eq!(session.revision(), before);
        session.execute(EditCommand::Undo {})?;
        assert!(session.project().scenes[0].cameras.is_empty());
        Ok(())
    }
}
