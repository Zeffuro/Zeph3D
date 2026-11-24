use std::path::Path;

use glam::Mat4;

use super::*;
use crate::EntityScene;

const SCENE: &str = "entity-workshop";

fn workshop() -> Result<EditSession> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    EditSession::load(&path)
}

fn scene(session: &EditSession) -> &EntityScene {
    session
        .inspect_scene(SCENE)
        .unwrap()
        .scene
        .entities()
        .unwrap()
}

fn world(session: &EditSession, entity: &str) -> Mat4 {
    scene(session)
        .world_transforms(entity)
        .unwrap()
        .unwrap()
        .world
}

fn reparent(entity: &str, parent: Option<&str>, mode: ReparentMode) -> EditCommand {
    EditCommand::ReparentEntity {
        scene: SCENE.into(),
        entity: entity.into(),
        parent: parent.map(str::to_owned),
        mode,
    }
}

fn set_transform(
    session: &mut EditSession,
    entity: &str,
    transform: EntityTransform,
) -> Result<()> {
    session.execute(EditCommand::SetEntityTransform {
        scene: SCENE.into(),
        entity: entity.into(),
        transform,
    })
}

#[test]
fn keep_world_reparents_a_subtree_under_reflection_and_undoes_in_one_step() -> Result<()> {
    let mut session = workshop()?;
    set_transform(
        &mut session,
        "right-marker",
        EntityTransform {
            translation: [1.32, -0.5, 0.12],
            rotation_degrees: [21.0, 25.0, 40.0],
            scale: [-0.4, 0.4, 0.4],
        },
    )?;
    session.execute(EditCommand::CreateEntity {
        scene: SCENE.into(),
        entity: Entity {
            id: "calibration-child".into(),
            name: "Calibration child".into(),
            parent: Some("beacon".into()),
            transform: EntityTransform {
                translation: [0.2, 0.5, -0.3],
                rotation_degrees: [5.0, -37.0, 18.0],
                scale: [0.5, 0.7, 1.0],
            },
            visual: None,
            components: Default::default(),
        },
    })?;
    let before = session.manifest_json()?;
    let pose = [
        world(&session, "beacon"),
        world(&session, "calibration-child"),
    ];
    let before_ids: Vec<_> = scene(&session)
        .entities
        .iter()
        .map(|row| row.id.clone())
        .collect();
    let revision = session.revision();

    session.execute(reparent(
        "beacon",
        Some("right-marker"),
        ReparentMode::KeepWorld,
    ))?;
    let moved = session.manifest_json()?;
    let scene_after = scene(&session);
    assert_eq!(session.revision(), revision + 1);
    assert!(scene_after.entities[1].transform.scale[0] < 0.0);
    assert_eq!(
        scene_after.entities[1].parent.as_deref(),
        Some("right-marker")
    );
    assert!(
        scene_after
            .entities
            .iter()
            .map(|row| &row.id)
            .eq(&before_ids)
    );
    assert!(world(&session, "beacon").abs_diff_eq(pose[0], 2.0e-6));
    assert!(world(&session, "calibration-child").abs_diff_eq(pose[1], 2.0e-6));
    session.execute(reparent(
        "beacon",
        Some("right-marker"),
        ReparentMode::KeepWorld,
    ))?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    assert_eq!(session.revision(), revision);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, moved);

    session.execute(reparent("beacon", None, ReparentMode::KeepWorld))?;
    assert!(world(&session, "beacon").abs_diff_eq(pose[0], 2.0e-6));
    assert!(world(&session, "calibration-child").abs_diff_eq(pose[1], 2.0e-6));
    assert!(scene(&session).entities[1].parent.is_none());
    Ok(())
}

#[test]
fn rejected_keep_world_edits_preserve_the_manifest_and_redo_history() -> Result<()> {
    let mut session = workshop()?;
    set_transform(
        &mut session,
        "right-marker",
        EntityTransform {
            rotation_degrees: [0.0, 33.0, 0.0],
            scale: [2.0, 0.5, 1.3],
            ..Default::default()
        },
    )?;
    session.execute(EditCommand::SetSceneTitle {
        scene: SCENE.into(),
        title: "Future title".into(),
    })?;
    session.execute(EditCommand::Undo {})?;
    let before = session.manifest_json()?;
    let revision = session.revision();
    let cases = [
        (
            reparent("beacon", Some("right-marker"), ReparentMode::KeepWorld),
            "shear",
        ),
        (
            reparent("beacon", Some("missing"), ReparentMode::KeepWorld),
            "unknown parent",
        ),
        (
            reparent("assembly", Some("beacon"), ReparentMode::KeepWorld),
            "cycle",
        ),
    ];
    for (command, reason) in cases {
        let error = session.execute(command).unwrap_err();
        assert!(format!("{error:#}").contains(reason), "{error:#}");
        assert_eq!(session.manifest_json()?, before);
        assert_eq!(session.revision(), revision);
        assert!(session.can_undo() && session.can_redo());
    }

    let original_local = scene(&session).entities[1].transform;
    let old_world = world(&session, "beacon");
    let legacy: EditCommand = serde_json::from_str(
        r#"{"command":"reparent_entity","scene":"entity-workshop","entity":"beacon","parent":"right-marker"}"#,
    )?;
    assert!(matches!(
        legacy,
        EditCommand::ReparentEntity {
            mode: ReparentMode::KeepLocal,
            ..
        }
    ));
    session.execute(legacy)?;
    assert_eq!(scene(&session).entities[1].transform, original_local);
    assert!(!world(&session, "beacon").abs_diff_eq(old_world, 0.1));
    Ok(())
}

#[test]
fn keep_world_rejects_lost_translation_precision() -> Result<()> {
    let mut session = workshop()?;
    set_transform(
        &mut session,
        "right-marker",
        EntityTransform {
            translation: [1_000_000.0, 0.0, 0.0],
            ..Default::default()
        },
    )?;
    set_transform(
        &mut session,
        "beacon",
        EntityTransform {
            translation: [0.018, 0.32, 0.0],
            ..Default::default()
        },
    )?;
    let before = session.manifest_json()?;
    let error = session
        .execute(reparent(
            "beacon",
            Some("right-marker"),
            ReparentMode::KeepWorld,
        ))
        .unwrap_err();
    assert!(format!("{error:#}").contains("precision"), "{error:#}");
    assert_eq!(session.manifest_json()?, before);
    Ok(())
}
