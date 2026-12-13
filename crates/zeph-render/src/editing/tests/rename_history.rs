use anyhow::Result;
use serde_json::{Value, json};

use super::{Change, EditCommand, EditSession, SceneEditEffects};

fn scene(id: &str, entities: Vec<Value>) -> Value {
    json!({
        "id": id, "title": id, "background": [0, 0, 0],
        "geometry": {"type": "entities", "entities": entities}
    })
}

fn session(scenes: Vec<Value>) -> Result<EditSession> {
    from_value(json!({"version":1,"title":"Rename history","default_scene":"room","scenes":scenes}))
}

fn from_value(project: Value) -> Result<EditSession> {
    EditSession::read_manifest(serde_json::to_vec(&project)?.as_slice())
}

fn room(extra: usize) -> Value {
    let mut entities = vec![
        json!({"id":"first","name":"First"}),
        json!({"id":"shared-id","name":"Original"}),
    ];
    entities.extend((0..extra).map(|row| json!({"id":format!("row-{row}"),"name":"Filler"})));
    scene("room", entities)
}

fn rename(scene: &str, entity: &str, name: &str) -> EditCommand {
    EditCommand::RenameEntity {
        scene: scene.into(),
        entity: entity.into(),
        name: name.into(),
    }
}

fn delete(entity: &str) -> EditCommand {
    EditCommand::DeleteEntity {
        scene: "room".into(),
        entity: entity.into(),
    }
}

fn current_name<'a>(session: &'a EditSession, scene: &str, entity: &str) -> &'a str {
    &session
        .inspect_scene(scene)
        .unwrap()
        .scene
        .entities()
        .unwrap()
        .entities
        .iter()
        .find(|row| row.id == entity)
        .unwrap()
        .name
}

fn entity_effects() -> SceneEditEffects {
    SceneEditEffects {
        entities: true,
        ..Default::default()
    }
}

#[test]
fn entity_rename_history_keeps_names_and_revisions_in_a_dense_project() -> Result<()> {
    let mut session = session(vec![
        room(9_998),
        scene("other", vec![json!({"id":"shared-id","name":"First"})]),
    ])?;
    let initial = session.manifest_json()?;
    let names = ["First", "Δelta", "  Kept spaces  ", "Latest"];
    let mut previous = "Original";
    for (index, name) in names.into_iter().enumerate() {
        let observed = if index.is_multiple_of(2) {
            "room"
        } else {
            "other"
        };
        assert_eq!(
            session.execute_for_scene(rename("room", "shared-id", name), observed)?,
            if observed == "room" {
                entity_effects()
            } else {
                SceneEditEffects::default()
            },
        );
        assert_eq!(current_name(&session, "room", "shared-id"), name);
        assert_eq!(current_name(&session, "other", "shared-id"), "First");
        assert!(matches!(
            session.undo[index].changes.as_slice(),
            [Change::EntityName(0, 1, saved)] if saved == previous
        ));
        session.mark_saved()?;
        assert_eq!(session.saved_revision(), (index + 1) as u64);
        assert!(!session.is_dirty());
        previous = name;
    }
    assert_eq!(
        session.undo_history().collect::<Vec<_>>(),
        ["Rename entity"; 4]
    );
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(reopened.manifest_json()?, saved);
    assert_eq!(current_name(&reopened, "room", "shared-id"), "Latest");
    assert!(!reopened.can_undo());

    for (name, prior) in
        names
            .into_iter()
            .rev()
            .zip(["  Kept spaces  ", "Δelta", "First", "Original"])
    {
        assert_eq!(
            session.execute_for_scene(EditCommand::Undo {}, "room")?,
            entity_effects()
        );
        assert_eq!(current_name(&session, "room", "shared-id"), prior);
        assert!(matches!(
            session.redo.last().unwrap().changes.as_slice(),
            [Change::EntityName(0, 1, saved)] if saved == name
        ));
        assert!(session.is_dirty());
    }
    assert_eq!(session.manifest_json()?, initial);
    for name in names {
        assert_eq!(
            session.execute_for_scene(EditCommand::Redo {}, "other")?,
            Default::default()
        );
        assert_eq!(current_name(&session, "room", "shared-id"), name);
    }
    assert_eq!(session.manifest_json()?, saved);
    assert!(!session.is_dirty());
    Ok(())
}

#[test]
fn entity_rename_history_preserves_validated_noop_and_structural_undo() -> Result<()> {
    let mut session = session(vec![room(0)])?;
    let initial = session.manifest_json()?;
    session.execute(rename("room", "shared-id", "Renamed"))?;
    let renamed = session.manifest_json()?;
    session.execute(delete("first"))?;
    let removed = session.manifest_json()?;

    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, renamed);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    for edit in [
        rename("room", "shared-id", "\n"),
        rename("room", "missing", "New"),
    ] {
        assert!(session.execute(edit).is_err());
        assert_eq!(session.manifest_json()?, initial);
        assert_eq!(session.redo_history().len(), 2);
        assert!(session.undo.is_empty());
    }
    session.execute(EditCommand::Redo {})?;
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, removed);

    session.execute(EditCommand::Undo {})?;
    session.mark_saved()?;
    let revision = session.revision();
    assert!(session.can_redo());
    assert_eq!(
        session.execute_for_scene(rename("room", "shared-id", "Renamed"), "room")?,
        Default::default(),
    );
    assert_eq!(session.undo_history().last(), Some("Rename entity"));
    assert_eq!(session.revision(), revision);
    assert!(!session.is_dirty());
    assert!(!session.can_redo());
    assert_eq!(session.manifest_json()?, renamed);
    for edit in [EditCommand::Undo {}, EditCommand::Redo {}] {
        assert_eq!(session.execute_for_scene(edit, "room")?, Default::default());
        assert_eq!(session.revision(), revision);
        assert_eq!(session.manifest_json()?, renamed);
    }
    Ok(())
}

#[test]
fn entity_rename_history_keeps_compound_snapshots_when_rows_can_disappear() -> Result<()> {
    let mut session = session(vec![room(0)])?;
    let initial = session.manifest_json()?;
    session.begin_transaction()?;
    session.preview_transaction([rename("room", "shared-id", "Preview")])?;
    assert_eq!(current_name(&session, "room", "shared-id"), "Preview");
    assert!(matches!(
        session.transaction.as_ref().unwrap().changes.as_slice(),
        [Change::Entities(0, ..)]
    ));
    assert!(
        session
            .preview_transaction([
                rename("room", "shared-id", "Broken preview"),
                delete("missing"),
            ])
            .is_err()
    );
    assert_eq!(current_name(&session, "room", "shared-id"), "Preview");
    session.cancel_transaction()?;
    assert_eq!(session.manifest_json()?, initial);
    assert!(!session.can_undo());

    session.execute_batch(
        "Rename and remove",
        [rename("room", "shared-id", "Removed"), delete("shared-id")],
    )?;
    assert!(matches!(
        session.undo[0].changes.as_slice(),
        [Change::Entities(0, ..), Change::Entities(0, ..)]
    ));
    let removed = session.manifest_json()?;
    assert_eq!(
        session.execute_for_scene(EditCommand::Undo {}, "room")?,
        entity_effects()
    );
    assert_eq!(session.manifest_json()?, initial);
    assert_eq!(
        session.execute_for_scene(EditCommand::Redo {}, "room")?,
        entity_effects()
    );
    assert_eq!(session.manifest_json()?, removed);
    Ok(())
}

#[test]
fn entity_rename_history_preserves_prefab_names_and_behavior_graph_state() -> Result<()> {
    let mut linked = from_value(json!({
        "version":1,"title":"Linked names","default_scene":"room",
        "prefabs":{"piece":{"version":1,"entities":[{"id":"leaf","name":"Leaf"}]}},
        "scenes":[{"id":"room","title":"Room","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"anchor","name":"Anchor"}],
                "prefab_instances":[{"anchor":"anchor","prefab":"piece"}]}}]
    }))?;
    let geometry = linked.project().scenes[0].entities().unwrap();
    let member = geometry
        .entities
        .iter()
        .find(|row| geometry.prefab_member(&row.id).is_some())
        .unwrap()
        .id
        .clone();
    let initial = linked.manifest_json()?;
    linked.execute(rename("room", &member, "Override"))?;
    assert!(matches!(
        linked.undo[0].changes.as_slice(),
        [Change::Entities(0, ..)]
    ));
    let overridden = linked.manifest_json()?;
    let reopened = EditSession::read_manifest(overridden.as_slice())?;
    assert_eq!(current_name(&reopened, "room", &member), "Override");
    linked.execute(EditCommand::Undo {})?;
    assert_eq!(linked.manifest_json()?, initial);
    linked.execute(EditCommand::Redo {})?;
    assert_eq!(linked.manifest_json()?, overridden);

    let mut graph = from_value(json!({
        "version":1,"title":"Graph names","default_scene":"room",
        "behavior_graphs":{"behavior-graph/idle":{"initial":"Idle","states":[{"name":"Idle"}]}},
        "scenes":[{"id":"room","title":"Room","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"actor","name":"Actor","components":[
                    {"type":"zeph/behavior-state-machine","version":1,
                     "fields":{"graph":"behavior-graph/idle"}}]},
                {"id":"shared-id","name":"Original"}]}}]
    }))?;
    let initial = graph.manifest_json()?;
    graph.execute(rename("room", "shared-id", "Renamed"))?;
    assert!(matches!(
        graph.undo[0].changes.as_slice(),
        [Change::Entities(0, ..)]
    ));
    graph.execute(EditCommand::Undo {})?;
    assert_eq!(graph.manifest_json()?, initial);
    let owner = &graph.project().scenes[0].entities().unwrap().entities[0];
    assert!(owner.components.behavior_graph_binding().is_some());
    Ok(())
}
