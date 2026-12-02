use std::path::Path;

use zeph_render::editing::EditSession;

use crate::editor::{entities::Preset, navigation::CameraCommand};

use super::*;

const SCENE: &[u8] = br#"{
    "version":1,"title":"Placed cameras","default_scene":"main",
    "scenes":[{"id":"main","title":"Main","background":[0,0,0],"geometry":{
        "type":"entities","entities":[{"id":"rig","name":"Rig","transform":{
            "translation":[2,1,-1],"rotation_degrees":[20,-35,12],"scale":[2,3,1]
        }}]}}]
}"#;

#[test]
fn placed_camera_authoring_creates_and_binds_an_entity_in_one_undo_step() -> Result<()> {
    let mut editor = Editor::from_session(EditSession::read_manifest(SCENE)?, Path::new("."), None);
    let before = editor.session.manifest_json()?;
    let free = editor.editor_camera().unwrap();
    editor.create_entity_preset(Preset::Camera, Some("rig".into()))?;
    let camera = editor.selected_placed_camera().unwrap();
    assert_eq!(camera.attached_to.as_deref(), editor.entities.selected());
    let look = camera.authored_camera(editor.camera_scene().unwrap())?;
    assert!(Vec3::from_array(look.eye()).distance(Vec3::from_array(free.eye())) < 1.0e-4);
    assert!(look.rotation().dot(free.rotation()).abs() > 0.99999);
    let created = editor.session.manifest_json()?;
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, before);
    editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(editor.session.manifest_json()?, created);
    assert_eq!(
        EditSession::read_manifest(created.as_slice())?.manifest_json()?,
        created
    );
    Ok(())
}

#[test]
fn placed_camera_authoring_look_through_follows_the_rig_and_detach_keeps_the_pose() -> Result<()> {
    let mut editor = Editor::from_session(EditSession::read_manifest(SCENE)?, Path::new("."), None);
    editor.create_entity_preset(Preset::Camera, Some("rig".into()))?;
    let id = editor.selected_placed_camera().unwrap().id.clone();
    editor.navigate(CameraCommand::SelectSceneCamera {
        camera: Some(id.clone()),
    })?;
    editor.apply_camera_settings(Change::SetPlay(Some(id.clone())), "")?;
    let before = editor.editor_camera().unwrap();
    let mut transform = editor.camera_scene().unwrap().entities().unwrap().entities[0].transform;
    transform.translation[0] += 3.0;
    editor.apply_edit(EditCommand::SetEntityTransform {
        scene: "main".into(),
        entity: "rig".into(),
        transform,
    })?;
    let moved = editor.editor_camera().unwrap();
    assert!(
        Vec3::from_array(moved.eye()).distance(Vec3::from_array(before.eye()) + Vec3::X * 3.0)
            < 1.0e-4
    );
    assert_eq!(
        editor.camera_scene().unwrap().cameras.play.as_deref(),
        Some(id.as_str())
    );
    editor.apply_camera_settings(Change::Detach(id), "")?;
    assert!(editor.selected_placed_camera().is_none());
    let detached = editor.editor_camera().unwrap();
    assert!(Vec3::from_array(detached.eye()).distance(Vec3::from_array(moved.eye())) < 1.0e-4);
    assert!(detached.rotation().dot(moved.rotation()).abs() > 0.99999);
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(editor.preview_scene_camera().unwrap().attached_to.is_some());
    Ok(())
}

#[test]
fn placed_camera_authoring_aligns_to_the_view_and_keeps_its_lens() -> Result<()> {
    let mut editor = Editor::from_session(EditSession::read_manifest(SCENE)?, Path::new("."), None);
    editor.create_entity_preset(Preset::Camera, Some("rig".into()))?;
    let placed = editor.selected_placed_camera().unwrap().clone();
    let before = editor.session.manifest_json()?;
    editor.navigate(CameraCommand::Orbit {
        yaw: 0.4,
        pitch: -0.15,
    })?;
    editor.navigate(CameraCommand::Dolly { steps: 2.0 })?;
    let viewport = editor.editor_camera().unwrap();
    let old = placed.authored_camera(editor.camera_scene().unwrap())?;
    assert!(Vec3::from_array(old.eye()).distance(Vec3::from_array(viewport.eye())) > 0.1);
    editor.apply_camera_settings(Change::Update(placed.id.clone()), "")?;
    let aligned = editor.selected_placed_camera().unwrap();
    assert_eq!(aligned, &placed);
    let pose = aligned.authored_camera(editor.camera_scene().unwrap())?;
    assert!(Vec3::from_array(pose.eye()).distance(Vec3::from_array(viewport.eye())) < 1.0e-4);
    assert!(pose.rotation().dot(viewport.rotation()).abs() > 0.99999);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, before);
    Ok(())
}

#[test]
fn placed_camera_preview_rebuilds_after_camera_and_layer_history() -> Result<()> {
    use crate::editor::PreviewRestart;
    use zeph_render::{CameraFollow, CameraMotion, CollisionLayer};

    let mut editor = Editor::from_session(EditSession::read_manifest(SCENE)?, Path::new("."), None);
    editor.create_entity_preset(Preset::Camera, None)?;
    let id = editor.selected_placed_camera().unwrap().id.clone();
    editor.restart_preview = None;
    editor.apply_camera_settings(
        Change::Motion(
            id,
            Some(CameraMotion::Follow(CameraFollow {
                follow: Some("rig".into()),
                ..CameraFollow::default()
            })),
        ),
        "",
    )?;
    assert!(matches!(
        editor.restart_preview,
        Some(PreviewRestart::PreserveTick)
    ));

    for edit in [
        EditCommand::SetCollisionLayers {
            layers: vec![CollisionLayer {
                id: zeph_asset::AssetId::parse("world/wall")?,
                name: "Walls".into(),
            }],
        },
        EditCommand::Undo {},
        EditCommand::Redo {},
        EditCommand::Undo {},
        EditCommand::Undo {},
    ] {
        editor.restart_preview = None;
        editor.apply_edit(edit)?;
        assert!(matches!(
            editor.restart_preview,
            Some(PreviewRestart::PreserveTick)
        ));
    }
    Ok(())
}
