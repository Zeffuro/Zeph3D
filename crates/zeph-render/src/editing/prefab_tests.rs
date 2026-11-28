use crate::{EntityScene, EntityTransform, PrefabPlacement};

use super::*;

fn workshop() -> Result<EditSession> {
    EditSession::read_manifest(
        br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[{
                "id":"workshop","title":"Workshop","background":[0,0,0],
                "geometry":{"type":"entities","entities":[
                    {"id":"source","name":"Source"},
                    {"id":"cube","name":"Cube","parent":"source","visual":{"type":"cube"}}
                ]}
            }]
        }"#
        .as_slice(),
    )
}

fn scene(session: &EditSession) -> &EntityScene {
    let project = session.project();
    project.scenes[project.scene_index(Some("workshop")).unwrap()]
        .entities()
        .unwrap()
}

fn member<'a>(session: &'a EditSession, anchor: &str, path: &str) -> &'a Entity {
    let scene = scene(session);
    scene
        .entities
        .iter()
        .find(|row| {
            scene
                .prefab_member(&row.id)
                .is_some_and(|member| member.anchor == anchor && member.source == path)
        })
        .unwrap()
}

fn instance(session: &mut EditSession, prefab: &str, id: &str) -> Result<()> {
    session.execute(EditCommand::InstantiatePrefab {
        scene: "workshop".into(),
        prefab: prefab.into(),
        instance: id.into(),
        parent: None,
        transform: EntityTransform::default(),
    })
}

fn capture(session: &mut EditSession) -> Result<()> {
    session.execute(EditCommand::CapturePrefab {
        scene: "workshop".into(),
        prefab: "stand".into(),
        entities: vec!["source".into()],
    })
}

#[test]
fn source_edits_preserve_instance_overrides_and_round_trip_stable_ids() -> Result<()> {
    let mut session = workshop()?;
    capture(&mut session)?;
    instance(&mut session, "stand", "left")?;
    instance(&mut session, "stand", "right")?;
    let left = member(&session, "left", "cube").id.clone();
    let right = member(&session, "right", "cube").id.clone();
    assert_ne!(left, right);
    session.begin_transaction()?;
    session.preview_transaction([EditCommand::SetEntityTransform {
        scene: "workshop".into(),
        entity: left.clone(),
        transform: EntityTransform {
            translation: [0.75, 0.0, 0.0],
            ..Default::default()
        },
    }])?;
    assert_eq!(
        scene(&session).prefab_instances[0].overrides["cube"]
            .transform
            .translation,
        [Some(0.75), None, None]
    );
    assert!(session.commit_transaction()?);
    session.execute(EditCommand::Undo {})?;
    assert!(scene(&session).prefab_instances[0].overrides.is_empty());
    session.execute(EditCommand::Redo {})?;

    let mut updated = session.prefabs()["stand"].clone();
    updated
        .entities
        .iter_mut()
        .find(|row| row.id == "cube")
        .unwrap()
        .transform
        .translation = [1.5, 0.4, 0.0];
    let effects = session.execute_for_scene(
        EditCommand::DefinePrefab {
            prefab: "stand".into(),
            definition: updated.clone(),
        },
        "workshop",
    )?;
    assert!(effects.entities);
    assert_eq!(member(&session, "left", "cube").id, left);
    assert_eq!(member(&session, "right", "cube").id, right);
    assert_eq!(
        member(&session, "left", "cube").transform.translation,
        [0.75, 0.4, 0.0]
    );
    assert_eq!(
        member(&session, "right", "cube").transform.translation,
        [1.5, 0.4, 0.0]
    );

    let saved = session.manifest_json()?;
    assert!(!String::from_utf8_lossy(&saved).contains(&left));
    let reloaded = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(scene(&reloaded), scene(&session));
    assert_eq!(saved, reloaded.manifest_json()?);
    let revision = session.revision();
    updated.entities.retain(|row| row.id != "cube");
    let failure = session.execute(EditCommand::DefinePrefab {
        prefab: "stand".into(),
        definition: updated,
    });
    assert!(format!("{:#}", failure.unwrap_err()).contains("orphan prefab override"));
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, saved);

    session.execute(EditCommand::ApplyPrefabOverrides {
        scene: "workshop".into(),
        instance: "left".into(),
    })?;
    assert!(scene(&session).prefab_instances[0].overrides.is_empty());
    assert_eq!(
        member(&session, "right", "cube").transform.translation,
        [0.75, 0.4, 0.0]
    );
    assert!(
        session
            .execute_for_scene(EditCommand::Undo {}, "workshop")?
            .entities
    );
    assert_eq!(session.manifest_json()?, saved);
    session.execute(EditCommand::RevertPrefabOverrides {
        scene: "workshop".into(),
        instance: "left".into(),
        entity: Some(left),
    })?;
    assert_eq!(
        member(&session, "left", "cube").transform.translation,
        [1.5, 0.4, 0.0]
    );
    assert!(scene(&session).prefab_instances[0].overrides.is_empty());
    Ok(())
}

#[test]
fn nested_members_keep_parent_references_and_detach_as_ordinary_rows() -> Result<()> {
    let mut session = workshop()?;
    capture(&mut session)?;
    let mut nested = session.prefabs()["stand"].clone();
    nested.entities.retain(|row| row.id == "source");
    nested.instances.push(PrefabPlacement {
        anchor: "source".into(),
        prefab: "stand".into(),
    });
    session.execute(EditCommand::DefinePrefab {
        prefab: "nested".into(),
        definition: nested,
    })?;
    instance(&mut session, "nested", "nested-a")?;
    let path = "source/cube";
    let id = member(&session, "nested-a", path).id.clone();
    let world = scene(&session).world_transforms(&id)?.unwrap();
    assert!(
        session
            .execute(EditCommand::ReparentEntity {
                scene: "workshop".into(),
                entity: id.clone(),
                parent: None,
                mode: super::ReparentMode::KeepLocal,
            })
            .is_err()
    );
    session.execute(EditCommand::SetEntityVisual {
        scene: "workshop".into(),
        entity: id.clone(),
        visual: None,
    })?;
    let saved = session.manifest_json()?;
    assert_eq!(
        member(
            &EditSession::read_manifest(saved.as_slice())?,
            "nested-a",
            path
        )
        .visual,
        None
    );
    assert!(
        session
            .execute(EditCommand::ApplyPrefabOverrides {
                scene: "workshop".into(),
                instance: "nested-a".into(),
            })
            .is_err()
    );
    session.execute(EditCommand::DetachPrefab {
        scene: "workshop".into(),
        instance: "nested-a".into(),
    })?;
    assert!(scene(&session).prefab_member(&id).is_none());
    assert_eq!(scene(&session).world_transforms(&id)?.unwrap(), world);
    assert!(String::from_utf8_lossy(&session.manifest_json()?).contains(&id));
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, saved);
    Ok(())
}
