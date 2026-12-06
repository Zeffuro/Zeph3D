use serde_json::{Value, json};

use crate::{EntityScene, EntityTransform, EntityVisual, PrefabPlacement};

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
fn property_prefab_revert_clears_exact_stored_cells_and_restores_inheritance() -> Result<()> {
    let mut session = EditSession::read_manifest(
        br#"{
          "version":1,"title":"Project","default_scene":"workshop",
          "prefabs":{"stand":{"version":1,"entities":[
            {"id":"cube","name":"Cube","visual":{"type":"cube"},
             "transform":{"translation":[1,2,3]},
             "components":[{"type":"zeph/outline","version":1,"fields":{"width":4}},
                           {"type":"zeph/visual-offset","version":1}]}
          ]}},
          "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"left","name":"Anchor"}],
              "prefab_instances":[{"anchor":"left","prefab":"stand","overrides":{"cube":{
                "name":"Local",
                "visual":null,
                "transform":{"translation":[1,5,null]},
                "components":{"zeph/outline":{"type":"zeph/outline","version":1,"fields":{"width":7}},
                              "zeph/visual-offset":null}
              }}}]
            }
          }]
        }"#.as_slice(),
    )?;
    let id = member(&session, "left", "cube").id.clone();
    let before = session.manifest_json()?;
    let inspect = |session: &EditSession| -> Result<Value> {
        Ok(session.inspect_entity_properties("workshop", &id)?["components"].clone())
    };
    let properties = inspect(&session)?;
    let transform = |properties: &Value| {
        properties["zeph/transform"]["fields"]["translation"]["axis_origins"].clone()
    };
    assert_eq!(
        transform(&properties),
        json!({"x":"override","y":"override","z":"inherited"})
    );
    assert_eq!(
        properties["zeph/outline"]["fields"]["red"]["origin"],
        "override"
    );
    assert_eq!(
        properties["zeph/visual-offset"],
        json!({"present":false,"origin":"override"})
    );
    let revert = |component: &str, request: Value| json!({"scene":"workshop","entities":[&id],"component":component,"revert":request});
    let offset = revert("zeph/visual-offset", json!(true));
    let axis = revert("zeph/transform", json!({"translation":["x"]}));
    let apply = |session: &mut EditSession, edits: Vec<Value>| {
        let patch = serde_json::from_value(json!({"revision":session.revision(),"edits":edits}))?;
        session.apply_property_patch(patch)
    };
    let mut invalid = offset.clone();
    invalid["entities"] = json!([&id, "left"]);
    assert!(apply(&mut session, vec![axis.clone(), invalid]).is_err());
    assert_eq!(session.manifest_json()?, before);
    assert!(!session.has_active_transaction());
    assert!(!session.can_undo());
    assert!(
        apply(
            &mut session,
            vec![
                axis.clone(),
                revert("zeph/entity", json!(true)),
                revert("zeph/visual", json!(true)),
                offset,
                revert("zeph/outline", json!(true)),
            ]
        )?
        .changed
    );
    let after = session.manifest_json()?;
    let patch = &scene(&session).prefab_instances[0].overrides["cube"];
    assert_eq!(patch.transform.translation, [None, Some(5.0), None]);
    assert!(patch.components.is_empty());
    let cube = member(&session, "left", "cube");
    assert_eq!(cube.name, "Cube");
    assert_eq!(cube.visual, Some(EntityVisual::Cube));
    assert!(cube.components.get("zeph/visual-offset").is_some());
    let reopened = EditSession::read_manifest(after.as_slice())?;
    let properties = inspect(&reopened)?;
    assert_eq!(
        transform(&properties),
        json!({"x":"inherited","y":"override","z":"inherited"})
    );
    assert_eq!(properties["zeph/outline"]["fields"]["width"]["value"], 4.0);
    assert_eq!(
        properties["zeph/outline"]["fields"]["red"]["origin"],
        "inherited"
    );
    assert!(!apply(&mut session, vec![axis])?.changed);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, after);
    let mut definition = session.prefabs()["stand"].clone();
    definition.entities[0].transform.translation = [8.0, 6.0, 3.0];
    session.execute(EditCommand::DefinePrefab {
        prefab: "stand".into(),
        definition,
    })?;
    assert_eq!(
        member(&session, "left", "cube").transform.translation,
        [8.0, 5.0, 3.0]
    );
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
