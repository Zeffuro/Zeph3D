use crate::EditorCamera;

pub(super) struct CheckpointShot {
    camera: EditorCamera,
    ticks: u16,
    started: Option<u64>,
}

impl CheckpointShot {
    pub(super) fn new((camera, ticks): (EditorCamera, u16)) -> Self {
        Self {
            camera,
            ticks,
            started: None,
        }
    }

    pub(super) fn start(&mut self, tick: u64) {
        self.started = Some(tick);
    }

    pub(super) fn clear(&mut self) {
        self.started = None;
    }

    pub(super) fn camera_at(&self, tick: u64) -> Option<&EditorCamera> {
        let elapsed = tick.checked_sub(self.started?)?;
        (elapsed < u64::from(self.ticks)).then_some(&self.camera)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use anyhow::Result;
    use zeph_input::PlayerActions;
    use zeph_rhi::Extent;

    use crate::{
        MotionHistory, Project, SceneRenderer,
        editing::{EditCommand, EditSession},
    };

    #[test]
    fn checkpoint_shot_matches_saved_view_and_restarts_motion_on_each_cut() -> Result<()> {
        let manifest = br#"{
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
              {"id":"relay","name":"Relay","transform":{"translation":[0,1,-1]}},
              {"id":"spawn","name":"Spawn","transform":{"translation":[0,0.02,0]}}
            ],"character":{"actor":"actor","colliders":[{"entity":"floor"}],
              "checkpoints":[{"entity":"relay","spawn":"spawn"}]}}
          }]
        }"#;
        let mut edit = EditSession::read_manifest(manifest.as_slice())?;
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
        let (camera, ticks) = project.scenes[0].checkpoint_camera().unwrap();
        let extent = Extent {
            width: 640,
            height: 360,
        };
        let mut history = MotionHistory::default();
        let time = Duration::ZERO;
        preview.frame_at_current_pose_with_camera(&project, extent, time, &camera)?;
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
                play.apply_input(if tick == 2 { interact } else { moving })?;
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
}
