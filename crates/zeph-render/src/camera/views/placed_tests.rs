use std::time::Duration;

use glam::{EulerRot, Quat, Vec3};
use zeph_input::PlayerActions;
use zeph_rhi::Extent;

use super::*;
use crate::{
    MovementBasis, Project, SceneRenderer, ViewStyle,
    editing::{EditCommand, EditSession},
};

const PROJECT: &str = r#"{
    "version":1,"title":"Camera rig","default_scene":"room",
    "scenes":[{"id":"room","title":"Room","background":[0,0,0],
        "geometry":{"type":"entities","entities":[
            {"id":"arm","name":"Arm","transform":{
                "translation":[4,-2,3],"rotation_degrees":[0,0,90],"scale":[-2,3,4]}},
            {"id":"lens","name":"Lens","parent":"arm","transform":{
                "translation":[1,2,-1],"rotation_degrees":[30,0,20]}}
        ]},
        "cameras":{"views":[{"id":"main","name":"Main","attached_to":"lens","pose":{
            "target":[0,0,0],"yaw":0,"pitch":0,"distance":4,"projection":"perspective",
            "orthographic_depth":6,"fov_y_degrees":60,"orthographic_height":5
        }}],"play":"main"}
    }]
}"#;

const CHARACTER: &[u8] = br#"{
    "version":1,"title":"Character cameras","default_scene":"room",
    "scenes":[{"id":"room","title":"Room","background":[0,0,0],
        "geometry":{"type":"entities","entities":[
            {"id":"actor","name":"Actor","transform":{"translation":[0,0.02,0]}},
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[5,0.2,5]},
              "visual":{"type":"cube"}},
            {"id":"mount","name":"Camera mount","transform":{"translation":[0,3,9]}}
        ],"character":{"actor":"actor","colliders":[{"entity":"floor"}]}}
    }]
}"#;

#[test]
fn placed_camera_composes_scaled_translation_and_rigid_roll() -> Result<()> {
    let project = Project::read_manifest(PROJECT.as_bytes())?;
    let scene = &project.scenes[0];
    let mut view = scene.cameras.find("main").unwrap().clone();
    let expected_eye = Vec3::new(-2.0, -4.0, -1.0);
    let expected_rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)
        * Quat::from_euler(EulerRot::XYZ, 30f32.to_radians(), 0.0, 20f32.to_radians());

    for projection in [
        EditorProjection::Perspective,
        EditorProjection::Orthographic,
    ] {
        view.pose.projection = projection;
        let camera = view.authored_camera(scene)?;
        assert!(Vec3::from_array(camera.eye()).abs_diff_eq(expected_eye, 1e-5));
        assert!(camera.rotation().dot(expected_rotation).abs() > 0.99999);
        assert!(camera.pose().roll.abs() > 0.3);
        let detached = EditorCamera::from_pose(camera.pose())?;
        assert!(Vec3::from_array(detached.eye()).abs_diff_eq(expected_eye, 1e-5));
        assert!(detached.rotation().dot(expected_rotation).abs() > 0.99999);

        for extent in [
            Extent {
                width: 640,
                height: 360,
            },
            Extent {
                width: 320,
                height: 500,
            },
        ] {
            let world = camera.guide_corners(extent, 6.0)?;
            let clip_from_world = camera.view(extent, ViewStyle::Standard).clip;
            let [corner_a, corner_b, _, corner_d] = world.map(Vec3::from_array);
            let expected_height = match projection {
                EditorProjection::Perspective => 12.0 * 30f32.to_radians().tan(),
                EditorProjection::Orthographic => 5.0,
            };
            assert!((corner_a.distance(corner_d) - expected_height).abs() < 1e-4);
            assert!(
                (corner_a.distance(corner_b)
                    - expected_height * extent.width as f32 / extent.height as f32)
                    .abs()
                    < 1e-4
            );
            for (point, [x, y]) in
                world
                    .into_iter()
                    .zip([[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]])
            {
                let clip = clip_from_world * Vec3::from_array(point).extend(1.0);
                assert!((clip.x / clip.w - x).abs() < 1e-5 && (clip.y / clip.w - y).abs() < 1e-5);
            }
        }
    }
    Ok(())
}

#[test]
fn missing_placed_camera_anchor_and_deleting_live_anchor_are_rejected() -> Result<()> {
    let bad = PROJECT.replace(r#""attached_to":"lens""#, r#""attached_to":"missing""#);
    let missing = Project::read_manifest(bad.as_bytes()).unwrap_err();
    assert!(format!("{missing:#}").contains("references missing entity \"missing\""));
    let mut session = EditSession::read_manifest(PROJECT.as_bytes())?;
    let before = session.manifest_json()?;
    let delete = || EditCommand::DeleteEntity {
        scene: "room".into(),
        entity: "lens".into(),
    };
    let error = session.execute(delete()).unwrap_err();
    assert!(format!("{error:#}").contains("Detach or remove the camera first"));
    assert!(!session.can_undo());
    assert_eq!(session.manifest_json()?, before);

    let scene = &session.project().scenes[0];
    let mut cameras = scene.cameras.clone();
    cameras.views[0].pose = cameras.views[0].authored_camera(scene)?.pose();
    cameras.views[0].attached_to = None;
    session.execute(EditCommand::SetSceneCameras {
        scene: "room".into(),
        cameras,
    })?;
    session.execute(delete())?;
    assert_eq!(
        session.project().scenes[0].cameras.play.as_deref(),
        Some("main")
    );
    session.execute(EditCommand::Undo {})?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    Ok(())
}

#[test]
fn character_play_renders_from_a_saved_fixed_or_follow_camera() -> Result<()> {
    let mut edit = EditSession::read_manifest(CHARACTER)?;
    let automatic = Project::read_manifest(CHARACTER)?;
    let extent = Extent {
        width: 640,
        height: 360,
    };
    let mut default_play = SceneRenderer::new(&automatic, 0)?;
    default_play.capture_viewport_projection(true);
    default_play.frame_at_current_pose(&automatic, extent, Duration::ZERO)?;
    let default_view = default_play
        .captured_viewport_projection()
        .unwrap()
        .clip_from_world();

    let mut cameras = SceneCameras::default();
    let pose = EditorCamera::for_scene(&automatic.scenes[0]).pose();
    cameras.views.push(SceneCamera {
        id: "fixed".into(),
        name: "Fixed angle".into(),
        attached_to: Some("mount".into()),
        pose,
        display: CameraDisplay::Scene,
    });
    cameras.views.push(SceneCamera {
        id: "follow".into(),
        name: "Follow angle".into(),
        attached_to: None,
        pose,
        display: CameraDisplay::Scene,
    });
    cameras.set_motion(
        "follow".into(),
        Some(CameraMotion::Follow(CameraFollow {
            follow: Some("actor".into()),
            offset: [0.0, 1.0, 6.0],
            position_damping: 0.0,
            ..CameraFollow::default()
        })),
    );

    let moving: PlayerActions =
        serde_json::from_str(r#"{"held":["move_right"],"pressed":[],"released":[]}"#)?;
    for id in ["fixed", "follow"] {
        cameras.play = Some(id.into());
        edit.execute(EditCommand::SetSceneCameras {
            scene: "room".into(),
            cameras: cameras.clone(),
        })?;
        let project = Project::read_manifest(edit.manifest_json()?.as_slice())?;
        let scene = &project.scenes[0];
        let view = scene.cameras.find(id).unwrap();
        let mut play = SceneRenderer::new(&project, 0)?;
        play.capture_viewport_projection(true);
        play.frame_at_current_pose(&project, extent, Duration::ZERO)?;
        assert_ne!(
            play.captured_viewport_projection()
                .unwrap()
                .clip_from_world(),
            default_view
        );
        let start_eye = Vec3::from_array(play.sampled_camera(scene, view)?.eye());
        let start_feet = Vec3::from_array(play.character_snapshot().unwrap().feet);

        for tick in 1..=10 {
            play.apply_input(&moving)?;
            play.frame_at_current_pose(&project, extent, Duration::from_millis(tick * 17))?;
        }
        let actual = play
            .captured_viewport_projection()
            .unwrap()
            .clip_from_world();
        let sampled = play.sampled_camera(scene, view)?;
        assert_eq!(
            actual,
            sampled.view(extent, scene.style).clip.to_cols_array_2d()
        );
        let feet = Vec3::from_array(play.character_snapshot().unwrap().feet);
        assert!(feet.x > start_feet.x + 0.1);
        let eye = Vec3::from_array(sampled.eye());
        if id == "fixed" {
            assert_eq!(eye, Vec3::new(0.0, 3.0, 9.0));
        } else {
            assert!(
                eye.abs_diff_eq(start_eye + feet - start_feet, 1e-5),
                "{eye:?}"
            );
        }
    }
    edit.execute(EditCommand::Undo {})?;
    assert_eq!(
        edit.project().scenes[0].cameras.play.as_deref(),
        Some("fixed")
    );
    edit.execute(EditCommand::Undo {})?;
    assert!(edit.project().scenes[0].cameras.is_empty());
    Ok(())
}

#[test]
fn separate_play_camera_and_camera_yaw_can_be_set_in_either_order() -> Result<()> {
    let edit = EditSession::read_manifest(CHARACTER)?;
    let scene = &edit.project().scenes[0];
    let mut character = scene.character().unwrap().clone();
    character.movement_basis = Some(MovementBasis::CameraYaw);
    let set_character = EditCommand::SetCharacter {
        scene: "room".into(),
        character: Some(Box::new(character)),
    };
    let mut cameras = SceneCameras::default();
    cameras.views.push(SceneCamera {
        id: "fixed".into(),
        name: "Fixed angle".into(),
        attached_to: Some("mount".into()),
        pose: EditorCamera::for_scene(scene).pose(),
        display: CameraDisplay::Scene,
    });
    cameras.play = Some("fixed".into());
    let set_camera = EditCommand::SetSceneCameras {
        scene: "room".into(),
        cameras,
    };
    for (first, second) in [
        (set_camera.clone(), set_character.clone()),
        (set_character, set_camera),
    ] {
        let mut edit = EditSession::read_manifest(CHARACTER)?;
        let original = edit.manifest_json()?;
        edit.execute(first)?;
        let intermediate = edit.manifest_json()?;
        edit.execute(second)?;
        let saved = edit.manifest_json()?;
        let reopened = EditSession::read_manifest(saved.as_slice())?;
        let scene = &reopened.project().scenes[0];
        assert_eq!(scene.cameras.play.as_deref(), Some("fixed"));
        assert_eq!(
            scene.character().unwrap().movement_basis,
            Some(MovementBasis::CameraYaw)
        );
        assert_eq!(scene.cameras.play_camera_blocker(scene, "fixed"), None);
        assert_eq!(reopened.manifest_json()?, saved);
        edit.execute(EditCommand::Undo {})?;
        assert_eq!(edit.manifest_json()?, intermediate);
        edit.execute(EditCommand::Undo {})?;
        assert_eq!(edit.manifest_json()?, original);
        edit.execute(EditCommand::Redo {})?;
        edit.execute(EditCommand::Redo {})?;
        assert_eq!(edit.manifest_json()?, saved);
    }
    Ok(())
}
