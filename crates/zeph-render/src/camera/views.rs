use std::{
    collections::{BTreeMap, HashSet},
    f32::consts::FRAC_PI_2,
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::{
    Camera, CameraFollow, CameraPath, EditorCamera, EditorProjection, FollowSample, MAX_DISTANCE,
    MIN_DISTANCE,
};
use crate::{CollisionLayer, Projection, Scene};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraDisplay {
    #[default]
    Scene,
    AsciiColor,
    AsciiDepth,
    AsciiContour,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CameraPose {
    pub target: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    #[serde(default, skip_serializing_if = "zero_rotation")]
    pub roll: f32,
    pub distance: f32,
    pub projection: EditorProjection,
    pub orthographic_depth: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fov_y_degrees: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orthographic_height: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SceneCamera {
    pub id: String,
    pub name: String,
    pub pose: CameraPose,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_to: Option<String>,
    #[serde(default)]
    pub display: CameraDisplay,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CameraMotion {
    Follow(CameraFollow),
    Path(CameraPath),
}

#[derive(Clone)]
pub(crate) struct ShotCamera {
    pub(crate) base: EditorCamera,
    pub(crate) path: Option<Arc<CameraPath>>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SceneCameras {
    pub views: Vec<SceneCamera>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checkpoint_shot: Option<CheckpointShotSettings>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    scripted_shots: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    motion: BTreeMap<String, CameraMotion>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointShotSettings {
    pub camera: String,
    pub ticks: u16,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub return_ticks: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub face_target: bool,
}

fn is_zero(ticks: &u16) -> bool {
    *ticks == 0
}

impl SceneCameras {
    pub const MAX_VIEWS: usize = 16;
    pub const MAX_SHOT_TICKS: u16 = zeph_gameplay::character::MAX_CAMERA_SHOT_TICKS;

    pub fn is_empty(&self) -> bool {
        self.views.is_empty()
            && self.play.is_none()
            && self.checkpoint_shot.is_none()
            && !self.scripted_shots
            && self.motion.is_empty()
    }

    pub fn find(&self, id: &str) -> Option<&SceneCamera> {
        self.views.iter().find(|view| view.id == id)
    }

    pub fn motion(&self, id: &str) -> Option<&CameraMotion> {
        self.motion.get(id)
    }

    pub fn set_motion(&mut self, id: String, motion: Option<CameraMotion>) {
        if let Some(motion) = motion {
            self.motion.insert(id, motion);
        } else {
            self.motion.remove(&id);
        }
    }

    pub(crate) fn validate_collision_layers(&self, layers: &[CollisionLayer]) -> Result<()> {
        for (id, motion) in &self.motion {
            if let CameraMotion::Follow(follow) = motion {
                follow
                    .resolve_obstruction_mask(layers)
                    .with_context(|| format!("camera {id:?}"))?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate_entity_targets(
        &self,
        entities: &crate::EntityScene,
        projection: Projection,
    ) -> Result<()> {
        let controller = entities.navigation.is_some() || entities.duel.is_some();
        ensure!(
            !controller
                || (self.play.is_none()
                    && self.views.iter().all(|view| view.attached_to.is_none())),
            "Clear the Play camera and placed cameras before adding a gameplay camera controller"
        );
        ensure!(
            !controller || self.motion.is_empty(),
            "Clear camera motion before adding a gameplay camera controller"
        );
        if let Some(character) = &entities.character {
            self.validate_character_camera_modes(projection)?;
            if character.resolved_facing() == crate::CharacterFacing::CameraYaw
                && let Some(view) = self.play.as_deref().and_then(|id| self.find(id))
                && self.motion(&view.id).is_none()
                && let Some(mount) = view.attached_to.as_deref()
            {
                character.validate_camera_mount(entities, mount)?;
            }
        }
        for view in &self.views {
            if let Some(id) = &view.attached_to {
                ensure!(
                    entities.entities.iter().any(|entity| &entity.id == id),
                    "Camera {:?} references missing entity {id:?}. Detach or remove the camera first.",
                    view.name
                );
            }
            if let Some(CameraMotion::Follow(follow)) = self.motion(&view.id) {
                follow.validate_targets(entities, view)?;
            }
        }
        Ok(())
    }

    pub fn checkpoint_shot(&self) -> Option<(&str, u16)> {
        self.checkpoint_shot
            .as_ref()
            .map(|shot| (shot.camera.as_str(), shot.ticks))
    }

    pub fn set_checkpoint_shot(&mut self, camera: Option<String>, ticks: u16) {
        self.set_checkpoint_shot_settings(camera.map(|camera| CheckpointShotSettings {
            camera,
            ticks,
            return_ticks: 0,
            face_target: false,
        }));
    }

    pub fn checkpoint_shot_settings(&self) -> Option<&CheckpointShotSettings> {
        self.checkpoint_shot.as_ref()
    }

    pub fn set_checkpoint_shot_settings(&mut self, shot: Option<CheckpointShotSettings>) {
        self.checkpoint_shot = shot;
    }

    pub fn scripted_shots(&self) -> bool {
        self.scripted_shots
    }

    pub fn set_scripted_shots(&mut self, enabled: bool) {
        self.scripted_shots = enabled;
    }

    pub fn shot_views(&self) -> impl Iterator<Item = &SceneCamera> {
        self.views.iter().filter(|view| self.is_shot_view(view))
    }

    fn is_shot_view(&self, view: &SceneCamera) -> bool {
        view.is_shot_pose()
            && match self.motion(&view.id) {
                None => true,
                Some(CameraMotion::Path(path)) => path
                    .keys
                    .iter()
                    .all(|key| key.pose.projection == EditorProjection::Perspective),
                Some(CameraMotion::Follow(_)) => false,
            }
    }

    pub fn allows_path(&self, scene: &Scene, view: &SceneCamera) -> bool {
        scene.supports_authored_cameras()
            && (scene.character().is_none()
                || (scene.supports_shot_paths()
                    && view.is_shot_pose()
                    && self.play.as_deref() != Some(view.id.as_str())))
    }

    pub fn play_camera_blocker(&self, scene: &Scene, id: &str) -> Option<&'static str> {
        scene.character()?;
        self.character_play_camera_blocker(id)
    }

    fn character_play_camera_blocker(&self, id: &str) -> Option<&'static str> {
        if self.checkpoint_shot.is_some() || self.scripted_shots {
            Some("Clear the Story Shot settings to choose a separate Play camera")
        } else if matches!(self.motion(id), Some(CameraMotion::Path(_))) {
            Some("Choose a fixed or Follow camera for Character Play")
        } else {
            None
        }
    }

    fn validate_character_camera_modes(&self, projection: Projection) -> Result<()> {
        if let Some(id) = &self.play
            && let Some(blocker) = self.character_play_camera_blocker(id)
        {
            anyhow::bail!(blocker);
        }
        ensure!(
            self.motion.iter().all(|(id, motion)| {
                !matches!(motion, CameraMotion::Path(_))
                    || (projection == Projection::Perspective
                        && self.find(id).is_some_and(|view| self.is_shot_view(view)))
            }),
            "Character shot paths require an unattached perspective camera with Scene display and perspective keys"
        );
        ensure!(
            self.checkpoint_shot.as_ref().is_none_or(|shot| {
                self.find(&shot.camera)
                    .is_some_and(|view| self.is_shot_view(view))
            }),
            "A checkpoint shot requires a saved perspective camera with Scene display"
        );
        Ok(())
    }

    pub(crate) fn shot_camera(&self, view: &SceneCamera) -> ShotCamera {
        let path = match self.motion(&view.id) {
            Some(CameraMotion::Path(path)) => Some(Arc::new(path.clone())),
            _ => None,
        };
        ShotCamera {
            base: EditorCamera::authored(view.pose),
            path,
        }
    }

    pub(crate) fn validate(&self, scene: &Scene) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        ensure!(
            scene.supports_authored_cameras(),
            "Scene cameras require a static 3D scene or a character scene"
        );
        ensure!(
            self.views.len() <= Self::MAX_VIEWS,
            "A scene can have at most {} cameras",
            Self::MAX_VIEWS
        );
        let mut ids = HashSet::with_capacity(self.views.len());
        let mut anchors = HashSet::new();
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
            if let Some(entity) = &view.attached_to {
                ensure!(
                    anchors.insert(entity.as_str()),
                    "Entity {entity:?} already anchors a scene camera"
                );
                view.validate_attachment(scene, entity)?;
            }
        }
        for (id, motion) in &self.motion {
            let view = self
                .find(id)
                .with_context(|| format!("Motion references missing camera {id:?}"))?;
            match motion {
                CameraMotion::Follow(follow) => follow.validate(scene, view)?,
                CameraMotion::Path(path) => path.validate()?,
            }
        }
        ensure!(
            self.play.as_deref().is_none_or(|id| ids.contains(id)),
            "Choose a Play camera from this scene"
        );
        if scene.character().is_some() {
            self.validate_character_camera_modes(scene.projection)?;
        }
        if self.scripted_shots {
            ensure!(
                scene.supports_scripted_shots(),
                "Scripted shots require a perspective character scene"
            );
            ensure!(
                self.shot_views().next().is_some(),
                "Scripted shots require a saved perspective camera with Scene display"
            );
        }
        if let Some(shot) = self.checkpoint_shot_settings() {
            ensure!(
                scene
                    .character()
                    .is_some_and(|character| !character.checkpoints.is_empty()),
                "A checkpoint shot requires a character checkpoint"
            );
            ensure!(
                (1..=Self::MAX_SHOT_TICKS).contains(&shot.ticks),
                "A checkpoint shot must last 1 to {} ticks",
                Self::MAX_SHOT_TICKS
            );
            ensure!(
                shot.return_ticks <= Self::MAX_SHOT_TICKS,
                "A checkpoint shot return must be 0 to {} ticks",
                Self::MAX_SHOT_TICKS
            );
            ensure!(
                shot.return_ticks == 0 || scene.projection == crate::Projection::Perspective,
                "A checkpoint shot with an eased return requires a perspective follow camera"
            );
        }
        Ok(())
    }
}

fn zero_rotation(value: &f32) -> bool {
    *value == 0.0
}

impl SceneCamera {
    pub(crate) fn ground_heading(rotation: Quat) -> Vec3 {
        let forward = (rotation * Vec3::NEG_Z).with_y(0.0);
        // A vertical view has no ground-facing forward. Use its screen-right axis.
        if forward.length_squared() <= 1e-8 {
            Vec3::Y.cross(rotation * Vec3::X).normalize()
        } else {
            forward.normalize()
        }
    }

    fn is_shot_pose(&self) -> bool {
        self.display == CameraDisplay::Scene
            && self.pose.projection == EditorProjection::Perspective
            && self.attached_to.is_none()
    }

    fn validate_attachment(&self, scene: &Scene, entity: &str) -> Result<()> {
        ensure!(
            scene.supports_placed_cameras(),
            "Placed cameras require a static 3D entity scene or a Character scene"
        );
        ensure!(
            scene.entities().is_some_and(|entities| entities
                .entities
                .iter()
                .any(|candidate| candidate.id == entity)),
            "Camera {:?} references missing entity {entity:?}. Detach or remove the camera first.",
            self.name
        );
        Ok(())
    }

    pub fn authored_camera(&self, scene: &Scene) -> Result<EditorCamera> {
        self.preview_camera(scene, 0.0)
    }

    pub fn preview_camera(&self, scene: &Scene, seconds: f64) -> Result<EditorCamera> {
        self.preview_camera_with_layers(scene, seconds, &[])
    }

    pub fn authored_camera_with_layers(
        &self,
        scene: &Scene,
        layers: &[CollisionLayer],
    ) -> Result<EditorCamera> {
        self.preview_camera_with_layers(scene, 0.0, layers)
    }

    pub fn preview_camera_with_layers(
        &self,
        scene: &Scene,
        seconds: f64,
        layers: &[CollisionLayer],
    ) -> Result<EditorCamera> {
        match scene.cameras.motion(&self.id) {
            Some(CameraMotion::Path(path)) => path.sample(seconds),
            Some(CameraMotion::Follow(follow)) => {
                let base = self.base_camera(scene)?;
                let entity = |id: &str| scene.entities()?.world_rigid_transform(id).ok().flatten();
                let target = follow.follow.as_deref().and_then(entity);
                let aim = follow.look_at.as_deref().and_then(entity);
                let (boxes, terrain) = if let Some(collision) = follow.collision {
                    let entities = scene
                        .entities()
                        .context("Camera collision requires an entity scene")?;
                    let obstacles = super::SceneObstacles::new(
                        entities,
                        layers,
                        std::iter::once(collision.source),
                    )?;
                    let blockers =
                        obstacles.blockers(follow, self.attached_to.as_deref(), layers)?;
                    let terrain = blockers
                        .terrain
                        .then(|| obstacles.terrain_probe(scene))
                        .transpose()?;
                    (obstacles.authored_boxes(&blockers.boxes), terrain)
                } else {
                    (Vec::new(), None)
                };
                FollowSample::new(base, follow, target, aim, |origin, delta, radius| {
                    super::sweep_obstacles(
                        boxes.iter().copied(),
                        terrain.as_deref(),
                        origin,
                        delta,
                        radius,
                    )
                })
                .camera(base)
            }
            None => self.base_camera(scene),
        }
    }

    pub(crate) fn base_camera(&self, scene: &Scene) -> Result<EditorCamera> {
        let Some(entity) = &self.attached_to else {
            return EditorCamera::from_pose(self.pose);
        };
        let (eye, rotation) = scene
            .entities()
            .context("Placed camera requires an authored entity scene")?
            .world_rigid_transform(entity)?
            .with_context(|| format!("Missing camera entity {entity:?}"))?;
        self.mounted_camera(eye, rotation)
    }

    pub(crate) fn mounted_camera(&self, eye: Vec3, rotation: Quat) -> Result<EditorCamera> {
        EditorCamera::from_pose(self.pose)?.with_mount_pose(eye, rotation)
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
                && self.roll.is_finite()
                && (MIN_DISTANCE..=MAX_DISTANCE).contains(&self.distance)
                && (0.0..=MAX_DISTANCE).contains(&self.orthographic_depth)
                && self
                    .fov_y_degrees
                    .is_none_or(|fov| (5.0..=150.0).contains(&fov))
                && self.orthographic_height.is_none_or(|height| {
                    (super::MIN_ORTHOGRAPHIC_HEIGHT..=MAX_DISTANCE).contains(&height)
                }),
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
            roll: self.camera.roll,
            distance: self.distance(),
            projection: self.projection(),
            orthographic_depth: self.orthographic_depth,
            fov_y_degrees: self.camera.fov_y_degrees,
            orthographic_height: self.camera.orthographic_height,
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
                roll: pose.roll,
                distance: pose.distance,
                framing_radius: pose.orthographic_depth,
                fov_y_degrees: pose.fov_y_degrees,
                orthographic_height: pose.orthographic_height,
                mount: None,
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
    pub fn supports_scripted_shots(&self) -> bool {
        self.supports_shot_paths()
    }

    pub fn supports_shot_paths(&self) -> bool {
        self.character().is_some() && self.projection == Projection::Perspective
    }

    pub fn supports_authored_cameras(&self) -> bool {
        EditorCamera::supports_scene(self) && self.navigation().is_none() && self.duel().is_none()
    }

    pub fn supports_placed_cameras(&self) -> bool {
        self.entities().is_some() && self.supports_authored_cameras()
    }

    pub(crate) fn play_camera_view(&self) -> Option<&SceneCamera> {
        self.cameras.find(self.cameras.play.as_deref()?)
    }

    pub(crate) fn checkpoint_camera(&self) -> Option<(ShotCamera, &CheckpointShotSettings)> {
        let shot = self.cameras.checkpoint_shot_settings()?;
        Some((
            self.cameras.shot_camera(self.cameras.find(&shot.camera)?),
            shot,
        ))
    }
}

#[cfg(test)]
mod placed_tests;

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
                    attached_to: None,
                    display: CameraDisplay::Scene,
                },
                SceneCamera {
                    id: "far".into(),
                    name: "Far".into(),
                    pose: far,
                    attached_to: None,
                    display: CameraDisplay::AsciiDepth,
                },
            ],
            play: Some("far".into()),
            ..SceneCameras::default()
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
