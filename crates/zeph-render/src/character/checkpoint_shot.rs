use glam::{Quat, Vec3};
use zeph_gameplay::character::CameraRig;
use zeph_scene::FIXED_HZ;

use crate::{CheckpointShotSettings, EditorCamera, camera::ShotCamera};

use super::{CharacterScene, facing_yaw, heading_direction};

pub(super) struct CheckpointShot {
    camera: ShotCamera,
    ticks: u16,
    return_ticks: u16,
    face_target: bool,
    timeline: Option<Timeline>,
}

struct Timeline {
    start: u64,
    return_at: u64,
    return_sample_at: u64,
}

impl Timeline {
    fn sample_seconds(&self, tick: u64) -> f64 {
        tick.min(self.return_sample_at).saturating_sub(self.start) as f64 / f64::from(FIXED_HZ)
    }
}

impl CheckpointShot {
    pub(super) fn new((camera, settings): (ShotCamera, &CheckpointShotSettings)) -> Self {
        Self {
            camera,
            ticks: settings.ticks,
            return_ticks: settings.return_ticks,
            face_target: settings.face_target,
            timeline: None,
        }
    }

    #[cfg(feature = "luau")]
    pub(super) fn scripted(camera: ShotCamera, hold_ticks: u16, return_ticks: u16) -> Self {
        Self {
            camera,
            ticks: hold_ticks,
            return_ticks,
            face_target: false,
            timeline: None,
        }
    }

    pub(super) fn start(&mut self, tick: u64) -> bool {
        let return_at = tick.saturating_add(u64::from(self.ticks));
        self.timeline = Some(Timeline {
            start: tick,
            return_at,
            return_sample_at: return_at,
        });
        self.face_target
    }

    pub(super) fn clear(&mut self) {
        self.timeline = None;
    }

    pub(super) fn skip_hold(&mut self, tick: u64) {
        if self.return_ticks > 0
            && let Some(timeline) = &mut self.timeline
            && (timeline.start..timeline.return_at).contains(&tick)
        {
            timeline.return_at = tick;
            timeline.return_sample_at = tick.saturating_sub(1).max(timeline.start);
        }
    }

    pub(super) fn active_at(&self, tick: u64) -> bool {
        self.timeline.as_ref().is_some_and(|timeline| {
            tick >= timeline.start
                && tick
                    < timeline
                        .return_at
                        .saturating_add(u64::from(self.return_ticks))
        })
    }

    pub(super) fn locks_camera_at(&self, tick: u64) -> bool {
        (self.return_ticks > 0 || self.face_target) && self.active_at(tick)
    }

    pub(super) fn start_tick_at(&self, tick: u64) -> Option<u64> {
        self.timeline
            .as_ref()
            .filter(|_| self.active_at(tick))
            .map(|timeline| timeline.start)
    }

    fn motion_cut_at(&self, tick: u64) -> Option<(u64, usize)> {
        let timeline = self.timeline.as_ref()?;
        let path = self.camera.path.as_deref()?;
        Some(path.cut_marker(timeline.sample_seconds(tick)))
    }

    #[cfg(feature = "luau")]
    pub(super) fn return_now(&mut self, tick: u64) {
        if self.return_ticks == 0 {
            self.clear();
        } else {
            self.skip_hold(tick);
        }
    }

    pub(super) fn camera_at(
        &self,
        tick: u64,
        rig: &CameraRig,
        aspect: f32,
    ) -> Option<EditorCamera> {
        let timeline = self.timeline.as_ref()?;
        if !self.active_at(tick) {
            return None;
        }
        let camera = self
            .camera
            .path
            .as_deref()
            .and_then(|path| path.sample_validated(timeline.sample_seconds(tick)).ok())
            .unwrap_or(self.camera.base);
        let elapsed = tick.saturating_sub(timeline.return_at);
        if elapsed == 0 {
            return Some(camera);
        }
        let t = elapsed as f32 / f32::from(self.return_ticks);
        Some(camera.return_to_follow(rig, t * t * (3.0 - 2.0 * t), aspect))
    }
}

impl CharacterScene {
    pub(crate) fn shot_camera(&self, aspect: f32) -> Option<EditorCamera> {
        self.shot_at(self.tick)?
            .camera_at(self.tick, &self.camera, aspect)
    }

    pub(crate) fn shot_start_tick(&self) -> Option<u64> {
        self.shot_at(self.tick)?.start_tick_at(self.tick)
    }

    pub(crate) fn shot_motion_cut(&self) -> Option<(u64, usize)> {
        self.shot_at(self.tick)?.motion_cut_at(self.tick)
    }

    pub(super) fn shot_at(&self, tick: u64) -> Option<&CheckpointShot> {
        #[cfg(feature = "luau")]
        if let Some(shot) = self.scripted_shots.active_at(tick) {
            return Some(&shot.playback);
        }
        self.checkpoint_shot
            .as_ref()
            .filter(|shot| shot.active_at(tick))
    }

    pub(super) fn locks_camera_at(&self, tick: u64) -> bool {
        #[cfg(feature = "luau")]
        if self.scripted_shots.active_at(tick).is_some() {
            return true;
        }
        self.checkpoint_shot
            .as_ref()
            .is_some_and(|shot| shot.locks_camera_at(tick))
    }

    pub(crate) fn locks_camera_input(&self) -> bool {
        self.locks_camera_at(self.tick)
    }

    pub(crate) fn needs_perspective_follow(&self) -> bool {
        #[cfg(feature = "luau")]
        if self.scripted_shots.enabled() {
            return true;
        }
        self.checkpoint_shot
            .as_ref()
            .is_some_and(|shot| shot.return_ticks != 0)
    }

    pub(super) fn apply_shot_facing(
        &mut self,
        target: Option<Vec3>,
        rotation: &mut Option<Quat>,
    ) -> bool {
        if let Some(target) = target {
            if let Some(pose) = rotation {
                let delta = facing_yaw(target) - facing_yaw(self.facing);
                *pose = Quat::from_rotation_y(delta) * *pose;
                let offset = self.shot_yaw_offset.unwrap_or_default() + delta;
                self.shot_yaw_offset = Some(offset.rem_euclid(std::f32::consts::TAU));
            } else {
                self.shot_yaw_offset = Some(0.0);
            }
            self.facing = target;
        }
        let turned = self.shot_yaw_offset.is_some();
        if turned && rotation.is_none() {
            let yaw =
                facing_yaw(self.facing) - facing_yaw(heading_direction(self.authored_rotation));
            *rotation = Some(Quat::from_rotation_y(yaw) * self.authored_rotation);
        }
        turned
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use anyhow::Result;
    use glam::Vec3;
    use zeph_input::PlayerActions;
    use zeph_rhi::Extent;
    use zeph_scene::Runtime;

    use crate::{
        CameraDisplay, CameraFollow, CameraInterpolation, CameraKey, CameraMotion, CameraPath,
        EditorProjection, MotionHistory, Project, Projection, SceneRenderer,
        editing::{EditCommand, EditSession},
    };

    const MANIFEST: &[u8] = br#"{
          "version":1,"title":"Checkpoint","default_scene":"ridge","scenes":[{
            "id":"ridge","title":"Ridge","background":[0,0,0],"hdr":{},
            "cameras":{"views":[{"id":"overlook","name":"Overlook","pose":{
              "target":[0,1,-1],"yaw":1.1,"pitch":-0.4,"distance":4,
              "projection":"perspective","orthographic_depth":0,"fov_y_degrees":51
            }}],"checkpoint_shot":{"camera":"overlook","ticks":2}},
            "geometry":{"type":"entities","entities":[
              {"id":"actor","name":"Scout","transform":{"translation":[0,0.02,0]}},
              {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[5,0.2,5]},
                "visual":{"type":"cube"}},
              {"id":"relay","name":"Relay","transform":{"translation":[0.55,1,-1]}},
              {"id":"spawn","name":"Spawn","transform":{"translation":[0,0.02,0]}}
            ],"character":{"actor":"actor","colliders":[{"entity":"floor"}],
              "checkpoints":[{"entity":"relay","spawn":"spawn"}]}}
          }]
        }"#;

    fn path(pose: crate::CameraPose) -> CameraPath {
        CameraPath {
            keys: vec![
                CameraKey {
                    time: 0.0,
                    pose,
                    interpolation: CameraInterpolation::Hold,
                },
                CameraKey {
                    time: 0.25,
                    pose: crate::CameraPose { yaw: 0.1, ..pose },
                    interpolation: CameraInterpolation::Smooth,
                },
                CameraKey {
                    time: 0.5,
                    pose: crate::CameraPose {
                        yaw: -0.4,
                        roll: 0.2,
                        fov_y_degrees: Some(32.0),
                        ..pose
                    },
                    interpolation: CameraInterpolation::Linear,
                },
            ],
            repeat: true,
        }
    }

    #[test]
    fn character_shot_path_validation_preserves_controller_restrictions() -> Result<()> {
        let mut project = Project::read_manifest(MANIFEST)?;
        let scene = &mut project.scenes[0];
        let mut cameras = scene.cameras.clone();
        let path = path(cameras.views[0].pose);
        cameras.set_motion("overlook".into(), Some(CameraMotion::Path(path.clone())));
        assert!(scene.supports_shot_paths());
        cameras.validate(scene)?;
        cameras.validate_entity_targets(scene.entities().unwrap(), scene.projection)?;
        assert_eq!(cameras.shot_views().count(), 1);

        let reject = |cameras: &crate::SceneCameras, scene: &crate::Scene| {
            assert!(cameras.validate(scene).is_err());
            assert!(
                cameras
                    .validate_entity_targets(scene.entities().unwrap(), scene.projection)
                    .is_err()
            );
        };
        let mut changed = cameras.clone();
        changed.play = Some("overlook".into());
        reject(&changed, scene);
        changed = cameras.clone();
        changed.views[0].attached_to = Some("relay".into());
        reject(&changed, scene);
        changed = cameras.clone();
        changed.views[0].display = CameraDisplay::AsciiDepth;
        reject(&changed, scene);
        changed = cameras.clone();
        changed.views[0].pose.projection = EditorProjection::Orthographic;
        reject(&changed, scene);
        changed = cameras.clone();
        let mut mixed = path;
        mixed.keys[1].pose.projection = EditorProjection::Orthographic;
        mixed.keys[1].interpolation = CameraInterpolation::Hold;
        mixed.validate()?;
        changed.set_motion("overlook".into(), Some(CameraMotion::Path(mixed)));
        reject(&changed, scene);
        changed.set_motion(
            "overlook".into(),
            Some(CameraMotion::Follow(CameraFollow {
                follow: Some("relay".into()),
                ..CameraFollow::default()
            })),
        );
        reject(&changed, scene);
        scene.projection = Projection::Isometric;
        assert!(!scene.supports_shot_paths());
        reject(&cameras, scene);
        Ok(())
    }

    #[test]
    fn checkpoint_shot_path_keeps_the_return_origin_and_resets_history_on_cuts() -> Result<()> {
        let mut edit = EditSession::read_manifest(MANIFEST)?;
        let mut cameras = edit.project().scenes[0].cameras.clone();
        let path = path(cameras.views[0].pose);
        let mut settings = cameras.checkpoint_shot_settings().unwrap().clone();
        settings.ticks = 45;
        settings.return_ticks = 6;
        cameras.set_motion("overlook".into(), Some(CameraMotion::Path(path.clone())));
        cameras.set_checkpoint_shot_settings(Some(settings));
        edit.execute(EditCommand::SetSceneCameras {
            scene: "ridge".into(),
            cameras,
        })?;
        let project = Project::read_manifest(edit.manifest_json()?.as_slice())?;
        let mut reference = Project::read_manifest(MANIFEST)?;
        reference.scenes[0].cameras.set_checkpoint_shot(None, 0);
        let extent = Extent {
            width: 640,
            height: 360,
        };
        let time = Duration::ZERO;
        let interact: PlayerActions =
            serde_json::from_str(r#"{"held":[],"pressed":["interact"],"released":[]}"#)?;
        let idle = PlayerActions::default();
        for early in [Some(16), Some(21), None] {
            let mut play = SceneRenderer::new(&project, 0)?;
            play.capture_viewport_projection(true);
            let mut preview = SceneRenderer::new(&reference, 0)?;
            preview.capture_viewport_projection(true);
            let mut history = MotionHistory::default();
            let return_at = early.unwrap_or(46);
            let origin_at = early.map_or(return_at, |tick| tick - 1);
            let end = return_at + 6;
            let sample = |tick: u64| path.sample((tick.min(origin_at) - 1) as f64 / 60.0);
            let origin = Vec3::from_array(sample(return_at)?.eye());
            for tick in 0..=end {
                if tick != 0 {
                    let actions = if tick == 1 || Some(tick) == early {
                        &interact
                    } else {
                        &idle
                    };
                    play.apply_input(actions)?;
                    preview.apply_input(&idle)?;
                }
                let (_, motion) = play.frame_at_current_pose_with_motion(
                    &project,
                    extent,
                    time,
                    None,
                    &mut history,
                )?;
                let path_cut =
                    [16, 31, 46].contains(&tick) && early.is_none_or(|early| tick < early);
                assert_eq!(
                    motion.unwrap().continuous,
                    tick > 1 && tick < end && !path_cut,
                    "tick {tick}, early {early:?}",
                );
                history.commit();
                let actual = play.character_snapshot().unwrap();
                let follow_eye = preview.character_snapshot().unwrap().camera_eye;
                assert_eq!(actual.checkpoint_shot, Some((1..end).contains(&tick)));
                if (1..=return_at).contains(&tick) {
                    preview.frame_at_current_pose_with_camera(
                        &reference,
                        extent,
                        time,
                        &sample(tick)?,
                    )?;
                    assert_eq!(
                        play.captured_viewport_projection()
                            .unwrap()
                            .clip_from_world(),
                        preview
                            .captured_viewport_projection()
                            .unwrap()
                            .clip_from_world(),
                    );
                }
                if tick == return_at + 3 {
                    let halfway = origin.lerp(Vec3::from_array(follow_eye), 0.5);
                    assert!(Vec3::from_array(actual.camera_eye).distance(halfway) < 1e-4);
                }
                if tick == end {
                    assert_eq!(actual.camera_eye, follow_eye);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn checkpoint_shot_matches_saved_view_and_restarts_motion_on_each_cut() -> Result<()> {
        let mut edit = EditSession::read_manifest(MANIFEST)?;
        let original = edit.project().scenes[0].cameras.clone();
        let mut cameras = original.clone();
        let edit_shot = |cameras| EditCommand::SetSceneCameras {
            scene: "ridge".into(),
            cameras,
        };
        cameras.set_checkpoint_shot(Some("missing".into()), 2);
        assert!(edit.execute(edit_shot(cameras.clone())).is_err());
        cameras.set_checkpoint_shot(Some("overlook".into()), 0);
        assert!(edit.execute(edit_shot(cameras.clone())).is_err());
        cameras.set_checkpoint_shot(Some("overlook".into()), 3);
        edit.execute(edit_shot(cameras.clone()))?;
        edit.execute(EditCommand::Undo {})?;
        assert_eq!(edit.project().scenes[0].cameras, original);
        edit.execute(EditCommand::Redo {})?;
        let saved = edit.manifest_json()?;
        let project = Project::read_manifest(saved.as_slice())?;
        assert_eq!(project.scenes[0].cameras, cameras);

        let mut play = SceneRenderer::new(&project, 0)?;
        let mut preview = SceneRenderer::new(&project, 0)?;
        play.capture_viewport_projection(true);
        preview.capture_viewport_projection(true);
        let (camera, settings) = project.scenes[0].checkpoint_camera().unwrap();
        let ticks = settings.ticks;
        let extent = Extent {
            width: 640,
            height: 360,
        };
        let mut history = MotionHistory::default();
        let time = Duration::ZERO;
        preview.frame_at_current_pose_with_camera(&project, extent, time, &camera.base)?;
        let expected = preview
            .captured_viewport_projection()
            .unwrap()
            .clip_from_world();
        let interact: PlayerActions =
            serde_json::from_str(r#"{"held":[],"pressed":["interact"],"released":[]}"#)?;
        let moving: PlayerActions =
            serde_json::from_str(r#"{"held":["move_forward"],"pressed":[],"released":[]}"#)?;
        let mut initial = None;
        for tick in 0..=u64::from(ticks) + 2 {
            if tick > 0 {
                play.apply_input(if tick == 2 { &interact } else { &moving })?;
            }
            let shot = (2..2 + u64::from(ticks)).contains(&tick);
            let character = play.character_snapshot().unwrap();
            assert_eq!(character.checkpoint_shot, Some(shot));
            if tick == 2 {
                initial = Some(character.feet);
                assert_eq!(character.last_interaction, Some("relay"));
            } else if shot {
                let [x, _, z] = initial.unwrap();
                assert!((character.feet[0] - x).hypot(character.feet[2] - z) < 1e-4);
            }
            let (_, motion) =
                play.frame_at_current_pose_with_motion(&project, extent, time, None, &mut history)?;
            let cut = tick == 2 || tick == 2 + u64::from(ticks);
            assert_eq!(motion.unwrap().continuous, tick > 0 && !cut);
            history.commit();
            let actual = play
                .captured_viewport_projection()
                .unwrap()
                .clip_from_world();
            assert_eq!(actual == expected, shot);
        }
        Ok(())
    }

    #[test]
    fn checkpoint_reveal_turns_the_actor_then_returns_and_releases_input() -> Result<()> {
        let mut edit = EditSession::read_manifest(MANIFEST)?;
        let mut cameras = edit.project().scenes[0].cameras.clone();
        let mut settings = cameras.checkpoint_shot_settings().unwrap().clone();
        settings.ticks = 8;
        settings.return_ticks = 601;
        settings.face_target = true;
        cameras.set_checkpoint_shot_settings(Some(settings.clone()));
        let edit_shot = |cameras| EditCommand::SetSceneCameras {
            scene: "ridge".into(),
            cameras,
        };
        assert!(edit.execute(edit_shot(cameras.clone())).is_err());
        settings.return_ticks = 6;
        cameras.set_checkpoint_shot_settings(Some(settings));
        edit.execute(edit_shot(cameras.clone()))?;
        let saved = edit.manifest_json()?;
        let project = Project::read_manifest(saved.as_slice())?;
        let scene = &project.scenes[0];
        assert_eq!(scene.cameras, cameras);

        let authored = scene.entities().unwrap();
        let interact: PlayerActions =
            serde_json::from_str(r#"{"held":[],"pressed":["interact"],"released":[]}"#)?;
        let blocked: PlayerActions = serde_json::from_str(
            r#"{"held":["move_right","camera_right"],"pressed":[],"released":[]}"#,
        )?;
        let reset: PlayerActions =
            serde_json::from_str(r#"{"held":[],"pressed":["reset"],"released":[]}"#)?;
        for return_at in [3, 9] {
            let mut runtime = Runtime::default();
            let mut entities = std::collections::HashMap::new();
            for entity in &authored.entities {
                entities.insert(
                    runtime.spawn(None, entity.transform.local(), None, None)?,
                    entity.id.clone(),
                );
            }
            let actor = *entities
                .iter()
                .find(|(_, id)| id.as_str() == "actor")
                .unwrap()
                .0;
            let mut character = super::CharacterScene::new(
                &project,
                authored.character.as_ref().unwrap(),
                authored,
                &entities,
                &mut runtime,
                scene.checkpoint_camera(),
            )?;
            character.step(&interact, &mut runtime, None)?;
            runtime.advance_current_pose(Duration::ZERO)?;
            let (feet, rotation) = runtime.extracted_rigid_transform(actor).unwrap();
            let expected = (Vec3::new(0.55, 1.0, -1.0) - feet).with_y(0.0).normalize();
            assert!((rotation * Vec3::NEG_Z).distance(expected) < 1e-5);
            let saved_view = character.shot_camera(1.0).unwrap();
            let yaw = character.camera.yaw();
            let mut midpoint = None;
            for tick in 2..return_at + 6 {
                character.step(
                    if return_at == 3 && tick == 3 {
                        &interact
                    } else {
                        &blocked
                    },
                    &mut runtime,
                    None,
                )?;
                let actual = character.shot_camera(1.0).unwrap();
                assert!((character.position() - feet).with_y(0.0).length() < 1e-5);
                assert_eq!(character.camera.yaw(), yaw);
                if tick <= return_at {
                    assert_eq!(actual, saved_view);
                }
                if tick == return_at + 3 {
                    midpoint = Some(Vec3::from_array(actual.eye()));
                }
            }
            assert!(
                midpoint
                    .unwrap()
                    .distance(Vec3::from_array(saved_view.eye()).lerp(character.camera.eye(), 0.5))
                    < 1e-4
            );
            character.step(&blocked, &mut runtime, None)?;
            assert!(!character.locks_camera_input());
            assert_ne!(character.camera.yaw(), yaw);
            assert_eq!(
                character.snapshot().camera_eye,
                character.camera.eye().to_array()
            );
            for _ in 0..3 {
                character.step(&blocked, &mut runtime, None)?;
            }
            assert!((character.position() - feet).with_y(0.0).length() > 1e-4);

            character.step(&interact, &mut runtime, None)?;
            assert!(character.locks_camera_input());
            character.step(&reset, &mut runtime, None)?;
            runtime.advance_current_pose(Duration::ZERO)?;
            assert!(character.shot_camera(1.0).is_none());
            let (_, rotation) = runtime.extracted_rigid_transform(actor).unwrap();
            assert!((rotation * Vec3::NEG_Z).distance(Vec3::NEG_Z) < 1e-5);
        }
        Ok(())
    }
}
