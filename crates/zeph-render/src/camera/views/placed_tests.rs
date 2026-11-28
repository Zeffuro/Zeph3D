use glam::{EulerRot, Quat, Vec3};
use zeph_rhi::Extent;

use super::*;
use crate::{
    Project, ViewStyle,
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
