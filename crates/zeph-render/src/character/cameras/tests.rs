use super::*;
use crate::{
    Project, SceneRenderer,
    editing::{EditCommand, EditSession, ReparentMode},
};

const FIXTURE: &[u8] = br#"{
    "version":1,"title":"Camera profiles","default_scene":"lab",
    "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
        "type":"entities","entities":[
            {"id":"actor","name":"Player"},
            {"id":"follow","name":"Follow Pivot","parent":"actor","transform":{"translation":[0,2,1]}},
            {"id":"eyes","name":"Eye Pivot","parent":"actor","transform":{"translation":[1,1,-1]}}
        ],
        "character":{"actor":"actor","camera_pivot":"follow","colliders":[],"camera":{
            "target_height":-0.5,"pitch":0.25,"look":{"sensitivity":2.0,"pivot_offset":[0.5,0.5]}
        }}
    }}]
}"#;

const MODES: [CameraPerspective; 2] = [
    CameraPerspective::FirstPerson,
    CameraPerspective::ThirdPerson,
];

fn world(project: &Project) -> &EntityScene {
    project.scenes[0].entities().unwrap()
}

fn controller(project: &Project) -> &CharacterSettings {
    world(project).character.as_ref().unwrap()
}

fn update(session: &mut EditSession, character: CharacterSettings) -> Result<()> {
    session.execute(EditCommand::SetCharacter {
        scene: "lab".into(),
        character: Some(Box::new(character)),
    })
}

#[test]
fn legacy_camera_profiles_split_only_when_shared_settings_are_edited() -> Result<()> {
    let project = Project::read_manifest(FIXTURE)?;
    let legacy = controller(&project);
    for (mode, other) in [(MODES[0], MODES[1]), (MODES[1], MODES[0])] {
        let mut settings = legacy.clone();
        let (mut camera, pivot) = legacy.authored_camera(mode);
        settings.set_authored_camera(camera, pivot.map(str::to_owned));
        assert!(settings.first_person_camera.is_none());
        assert_eq!(settings.camera.look.perspective, mode);
        if mode == CameraPerspective::ThirdPerson {
            camera.distance = 6.0;
            settings.set_authored_camera(camera, pivot.map(str::to_owned));
            assert!(settings.first_person_camera.is_none());
        }
        let previous_other = settings.clone();
        camera.target_height = 0.25;
        camera.look.sensitivity = 4.0;
        camera.look.pitch_limits = [-0.5, 0.5];
        camera.look.capture_on_drag = false;
        settings.set_authored_camera(camera, None);
        assert!(settings.first_person_camera.is_some());
        assert_eq!(settings.authored_camera(mode), (camera, None));
        let (other_camera, other_pivot) = settings.authored_camera(other);
        let (old_other, old_pivot) = previous_other.authored_camera(other);
        assert_eq!((other_camera, other_pivot), (old_other, old_pivot));
    }
    assert!(
        serde_json::to_value(legacy)?
            .get("first_person_camera")
            .is_none()
    );
    Ok(())
}

fn distinct_profiles(legacy: &CharacterSettings, shared_pivot: bool) -> CharacterSettings {
    let mut settings = legacy.clone();
    let (mut eyes, _) = settings.authored_camera(CameraPerspective::FirstPerson);
    eyes.target_height = -0.75;
    eyes.pitch = -0.125;
    eyes.yaw = 0.5;
    eyes.look.pitch_limits = [-0.25, 0.25];
    eyes.look.pivot_offset = [0.25, -0.5];
    eyes.look.sensitivity = 5.0;
    eyes.look.capture_on_drag = false;
    eyes.look.auto_capture = true;
    eyes.look.interpolate_movement = true;
    settings.set_authored_camera(
        eyes,
        Some(if shared_pivot { "follow" } else { "eyes" }.into()),
    );
    settings
}

#[test]
fn camera_perspective_selects_authored_profiles_in_runtime_after_reopen() -> Result<()> {
    let mut session = EditSession::read_manifest(FIXTURE)?;
    let mut settings = distinct_profiles(controller(session.project()), false);
    let [eyes, follow] = MODES.map(|mode| settings.resolve_camera(world(session.project()), mode));
    let expected = [eyes?, follow?];
    for (index, perspective) in MODES.into_iter().enumerate() {
        settings.camera.look.perspective = perspective;
        update(&mut session, settings.clone())?;
        let disk = session.manifest_json()?;
        let reopened = Project::read_manifest(disk.as_slice())?;
        let loaded = controller(&reopened);
        assert_eq!(loaded, &settings);
        assert_eq!(loaded.camera_config(world(&reopened))?, expected[index]);
        let scene = SceneRenderer::new(&reopened, 0)?;
        assert_eq!(
            scene.camera_auto_capture(&reopened),
            perspective == CameraPerspective::FirstPerson
        );
        assert_eq!(
            scene.camera_captures_pointer(),
            perspective == CameraPerspective::ThirdPerson
        );
        let frame = scene.character_snapshot().unwrap();
        assert_eq!(
            frame.camera_distance == 0.0,
            perspective == CameraPerspective::FirstPerson
        );
    }
    Ok(())
}

#[test]
fn camera_perspective_pivot_removal_preserves_both_relative_poses() -> Result<()> {
    for shared_pivot in [false, true] {
        let mut session = EditSession::read_manifest(FIXTURE)?;
        let mut config = distinct_profiles(controller(session.project()), shared_pivot);
        config.camera.look.perspective = CameraPerspective::ThirdPerson;
        update(&mut session, config.clone())?;
        let original = session.manifest_json()?;
        let scene = world(session.project());
        let expected = MODES.map(|mode| config.resolve_camera(scene, mode));
        let [first, third] = expected;
        let expected = [first?, third?];
        let mut detached = config.clone();
        detached.clear_camera_pivots(scene);
        for (index, mode) in MODES.into_iter().enumerate() {
            assert_eq!(detached.authored_camera(mode), (expected[index], None));
        }
        let pivot = if shared_pivot { "follow" } else { "eyes" };
        assert!(config.is_camera_pivot(pivot));
        assert!(
            session
                .execute(EditCommand::ReparentEntity {
                    scene: "lab".into(),
                    entity: pivot.into(),
                    parent: None,
                    mode: ReparentMode::KeepLocal,
                })
                .is_err()
        );
        assert_eq!(session.manifest_json()?, original);
        session.execute(EditCommand::DeleteEntity {
            scene: "lab".into(),
            entity: pivot.into(),
        })?;
        let scene = world(session.project());
        let updated = controller(session.project());
        assert!(!updated.is_camera_pivot(pivot));
        assert_eq!(
            updated.authored_camera(CameraPerspective::FirstPerson).1,
            None
        );
        assert_eq!(
            updated.authored_camera(CameraPerspective::ThirdPerson).1,
            if shared_pivot { None } else { Some("follow") }
        );
        for (index, mode) in MODES.into_iter().enumerate() {
            assert_eq!(updated.resolve_camera(scene, mode)?, expected[index]);
        }
        let after = session.manifest_json()?;
        session.execute(EditCommand::Undo {})?;
        assert_eq!(session.manifest_json()?, original);
        session.execute(EditCommand::Redo {})?;
        assert_eq!(session.manifest_json()?, after);
    }
    Ok(())
}
