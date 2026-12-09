use glam::Vec3;

use super::{EditCommand, EditSession, EntityTransform, Result};

#[test]
fn deleting_character_collider_requires_explicit_removal() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Collider deletion","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"actor","name":"Actor"},{"id":"roof","name":"Roof"}],
            "character":{"actor":"actor","colliders":[{"entity":"roof"}]}
        }}]}"#;
    let mut session = EditSession::read_manifest(manifest.as_slice())?;
    let original = session.manifest_json()?;
    let revision = session.revision();
    let delete = || EditCommand::DeleteEntity {
        scene: "lab".into(),
        entity: "roof".into(),
    };
    let error = session.execute(delete()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Remove the collider for \"roof\""),
        "{error:#}"
    );
    assert_eq!(session.manifest_json()?, original);
    assert_eq!(session.revision(), revision);
    let mut config = session.project().scenes[0]
        .entities()
        .unwrap()
        .character
        .clone()
        .unwrap();
    config.colliders.clear();
    session.execute(EditCommand::SetCharacter {
        scene: "lab".into(),
        character: Some(Box::new(config)),
    })?;
    session.execute(delete())?;
    assert!(
        !session.project().scenes[0]
            .entities()
            .unwrap()
            .entities
            .iter()
            .any(|entity| entity.id == "roof")
    );
    Ok(())
}

#[test]
fn deleting_character_root_removes_the_controller_and_undo_restores_both() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Delete character","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"desert-warrior","name":"Warrior","visual":{"type":"cube"}},
                {"id":"scenery","name":"Scenery","visual":{"type":"cube"}}
            ],
            "character":{"actor":"desert-warrior","feet_offset":-0.2,"colliders":[]}
        }}]}"#;
    let mut session = EditSession::read_manifest(manifest.as_slice())?;
    let before = session.manifest_json()?;
    session.execute(EditCommand::DeleteEntity {
        scene: "lab".into(),
        entity: "desert-warrior".into(),
    })?;
    let scene = session.project().scenes[0].entities().unwrap();
    assert!(scene.character.is_none());
    assert_eq!(scene.entities.len(), 1);
    assert_eq!(scene.entities[0].id, "scenery");
    let after = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, after);
    Ok(())
}

#[test]
fn deleting_character_camera_pivot_keeps_framing_and_restores_the_link_on_undo() -> Result<()> {
    for perspective in ["first_person", "third_person"] {
        let manifest = serde_json::json!({
            "version": 1, "title": "Remove camera pivot", "default_scene": "lab",
            "scenes": [{"id": "lab", "title": "Lab", "background": [0, 0, 0], "geometry": {
                "type": "entities",
                "entities": [
                    {"id": "actor", "name": "Player", "visual": {"type": "cube"}},
                    {"id": "pivot", "name": "Camera Pivot", "parent": "actor",
                     "transform": {"translation": [1.0, 2.0, -3.0]}},
                    {"id": "body", "name": "Body", "parent": "actor", "visual": {"type": "cube"}}
                ],
                "character": {
                    "actor": "actor", "camera_pivot": "pivot", "first_person_body": "body",
                    "colliders": [],
                    "camera": {"target_height": -0.5, "distance": 6.0, "look": {
                        "perspective": perspective, "pivot_offset": [0.25, 0.5],
                        "sensitivity": 0.75, "shoulder_offset": 0.625
                    }}
                }
            }}]
        });
        let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
        let original = session.manifest_json()?;
        let revision = session.revision();
        let mut expected = session.project().scenes[0]
            .entities()
            .unwrap()
            .character
            .clone()
            .unwrap();
        expected.camera_pivot = None;
        expected.camera.target_height = 1.5;
        expected.camera.look.pivot_offset = [1.25, 3.5];

        session.execute(EditCommand::DeleteEntity {
            scene: "lab".into(),
            entity: "pivot".into(),
        })?;
        let scene = session.project().scenes[0].entities().unwrap();
        assert_eq!(scene.character.as_ref(), Some(&expected));
        assert!(!scene.entities.iter().any(|entity| entity.id == "pivot"));
        assert_eq!(session.revision(), revision + 1);
        assert_eq!(session.undo_history().count(), 1);
        let saved = session.manifest_json()?;
        let reopened = EditSession::read_manifest(saved.as_slice())?;
        assert_eq!(reopened.manifest_json()?, saved);

        session.execute(EditCommand::Undo {})?;
        assert_eq!(session.manifest_json()?, original);
        session.execute(EditCommand::Redo {})?;
        assert_eq!(session.manifest_json()?, saved);
    }
    Ok(())
}

fn transform(entity: &str, transform: EntityTransform) -> EditCommand {
    EditCommand::SetEntityTransform {
        scene: "lab".into(),
        entity: entity.into(),
        transform,
    }
}

#[test]
fn leaf_transform_preview_preserves_world_validation_and_history() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Leaf transforms","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"leaf","name":"Leaf","parent":"middle","transform":{"translation":[-90000,0,0]}},
                {"id":"root","name":"Root","transform":{"translation":[250000,0,0],"scale":[-2,2,2]}},
                {"id":"middle","name":"Middle","parent":"root","transform":{"scale":[1.5,1,1]}}
            ]
        }}]}"#;
    let mut session = EditSession::read_manifest(manifest.as_slice())?;
    let original = session.manifest_json()?;
    let initial_revision = session.revision();
    let accepted = EntityTransform {
        translation: [-100_000.0, 1.0, 2.0],
        scale: [-2.0, 3.0, 1.0],
        ..Default::default()
    };

    session.begin_transaction()?;
    session.preview_transaction([transform("leaf", accepted)])?;
    let scene = session.project().scenes[0].entities().unwrap();
    scene.validate_structure()?;
    let pose = scene.world_transforms("leaf")?.unwrap();
    assert_eq!(pose.world.w_axis.truncate(), Vec3::new(550_000.0, 2.0, 4.0));
    assert_eq!(pose.world.x_axis.truncate(), Vec3::new(6.0, 0.0, 0.0));
    let preview = session.manifest_json()?;

    for rejected in [
        transform(
            "leaf",
            EntityTransform {
                translation: [-300_000.0, 1.0, 2.0],
                ..accepted
            },
        ),
        transform(
            "leaf",
            EntityTransform {
                scale: [1e-32; 3],
                ..accepted
            },
        ),
        transform(
            "middle",
            EntityTransform {
                translation: [-250_000.0, 0.0, 0.0],
                scale: [1.5, 1.0, 1.0],
                ..Default::default()
            },
        ),
    ] {
        let error = session.preview_transaction([rejected]).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("entity \"leaf\" has an out-of-range or singular world transform"),
            "{error:#}"
        );
        assert_eq!(session.manifest_json()?, preview);
        assert_eq!(session.revision(), initial_revision);
        assert!(!session.can_undo());
    }

    assert!(session.commit_transaction()?);
    assert_eq!(session.revision(), initial_revision + 1);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, preview);
    Ok(())
}

#[test]
fn leaf_transform_edit_still_validates_character_actor_constraints() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Actor transform","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"actor","name":"Actor"}],
            "character":{"actor":"actor","colliders":[]}
        }}]}"#;
    let mut session = EditSession::read_manifest(manifest.as_slice())?;
    let original = session.manifest_json()?;
    let error = session
        .execute(transform(
            "actor",
            EntityTransform {
                scale: [2.0; 3],
                ..Default::default()
            },
        ))
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("character actor root must have unit scale"),
        "{error:#}"
    );
    assert_eq!(session.manifest_json()?, original);
    assert!(!session.can_undo());
    Ok(())
}
