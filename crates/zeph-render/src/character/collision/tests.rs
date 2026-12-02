use serde_json::json;
use zeph_input::PlayerActions;

use super::*;
use crate::{
    CameraObstruction, Project, SceneRenderer, TerrainSettings,
    editing::{EditCommand, EditSession},
};

fn course() -> Result<EditSession> {
    let manifest = json!({
        "version": 1, "title": "Character Layers", "default_scene": "course",
        "collision_layers": [
            {"id":"world/ground","name":"Ground"},
            {"id":"world/props","name":"Props"},
            {"id":"world/camera","name":"Camera blockers"}
        ],
        "scenes": [{
            "id":"course","title":"Course","background":[0,0,0],
            "geometry":{
                "type":"entities",
                "entities":[
                    {"id":"actor","name":"Character","transform":{"translation":[0,0.7,0]}},
                    {"id":"prop","name":"Prop","transform":{"translation":[0,0.4,0],"scale":[1,0.12,1]}},
                    {"id":"wall","name":"Wall","transform":{"translation":[0,2,2],"scale":[1,2,0.12]}}
                ],
                "terrain":TerrainSettings::default(),
                "character":{
                    "actor":"actor",
                    "camera":{"distance":4.8,"target_height":1.3,"pitch":0.42},
                    "collision":{"motor":["world/ground"],"camera":["world/camera"],"terrain":["world/ground"]},
                    "respawn":{"kill_plane":-10},
                    "colliders":[
                        {"entity":"prop","membership":["world/props"]},
                        {"entity":"wall","membership":["world/camera"]}
                    ]
                }
            }
        }]
    });
    EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
}

fn play(project: &Project) -> Result<SceneRenderer> {
    let mut scene = SceneRenderer::new(project, 0)?;
    for _ in 0..30 {
        scene.apply_input(&PlayerActions::default())?;
    }
    Ok(scene)
}

fn character(session: &EditSession) -> CharacterSettings {
    session.project().scenes[0]
        .entities()
        .unwrap()
        .character
        .clone()
        .unwrap()
}

fn set_character(session: &mut EditSession, settings: CharacterSettings) -> Result<()> {
    session.execute(EditCommand::SetCharacter {
        scene: "course".into(),
        character: Some(Box::new(settings)),
    })
}

#[test]
fn named_character_layers_separate_motor_and_camera_on_real_colliders() -> Result<()> {
    let mut session = course()?;
    let render = play(session.project())?;
    let initial = render.character_snapshot().unwrap();
    assert_eq!(initial.ground, Some("terrain"));
    assert!(initial.camera_obstructed);

    let mut layers = session.project().collision_layers().to_vec();
    layers.reverse();
    layers[0].name = "Obstruction".into();
    session.execute(EditCommand::SetCollisionLayers { layers })?;
    let saved = session.manifest_json()?;
    let mut reloaded = EditSession::read_manifest(saved.as_slice())?;
    let render = play(reloaded.project())?;
    let reordered = render.character_snapshot().unwrap();
    assert_eq!(reordered.ground, initial.ground);
    assert_eq!(reordered.feet, initial.feet);
    assert_eq!(reordered.camera_eye, initial.camera_eye);

    let mut settings = character(&reloaded);
    settings.collision.camera = Some(Vec::new());
    set_character(&mut reloaded, settings.clone())?;
    let render = play(reloaded.project())?;
    let camera_clear = render.character_snapshot().unwrap();
    assert_eq!(camera_clear.ground, Some("terrain"));
    assert!(!camera_clear.camera_obstructed);

    settings.collision.motor = Some(Vec::new());
    set_character(&mut reloaded, settings)?;
    let render = play(reloaded.project())?;
    let falling = render.character_snapshot().unwrap();
    assert!(!falling.grounded && falling.feet[1] < 0.0);
    Ok(())
}

#[test]
fn automatic_camera_obstruction_mode_round_trips_and_respects_its_mask() -> Result<()> {
    let mut session = course()?;
    let before = session.manifest_json()?;
    let mut settings = character(&session);
    assert_eq!(settings.camera.obstruction, CameraObstruction::PullIn);
    assert!(!String::from_utf8_lossy(&before).contains("\"obstruction\""));

    settings.camera.obstruction = CameraObstruction::RaiseCamera;
    set_character(&mut session, settings.clone())?;
    let authored = session.manifest_json()?;
    let saved = EditSession::read_manifest(authored.as_slice())?;
    assert_eq!(character(&saved).camera, settings.camera);
    assert!(
        play(saved.project())?
            .character_snapshot()
            .unwrap()
            .camera_obstructed
    );
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);

    settings.collision.camera = Some(Vec::new());
    set_character(&mut session, settings)?;
    let scene = play(session.project())?;
    let view = scene.character_snapshot().unwrap();
    assert_eq!(view.ground, Some("terrain"));
    assert!(!view.camera_obstructed);
    assert!((view.camera_distance - 4.8).abs() < 1e-5);
    Ok(())
}

#[test]
fn named_character_layer_edits_validate_before_recording_history() -> Result<()> {
    let mut session = course()?;
    let before = session.manifest_json()?;
    let revision = session.revision();
    let mut settings = character(&session);
    settings.colliders[0].membership = Some(vec![AssetId::parse("world/missing")?]);
    let error = set_character(&mut session, settings).unwrap_err();
    assert!(format!("{error:#}").contains("unknown collision layer world/missing"));
    let layers = session.project().collision_layers()[1..].to_vec();
    let error = session
        .execute(EditCommand::SetCollisionLayers { layers })
        .unwrap_err();
    assert!(format!("{error:#}").contains("unknown collision layer world/ground"));
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, before);

    let mut settings = character(&session);
    settings.colliders[0].membership = settings.collision.motor.clone();
    set_character(&mut session, settings)?;
    let saved = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    let render = play(session.project())?;
    assert_eq!(render.character_snapshot().unwrap().ground, Some("prop"));
    Ok(())
}
