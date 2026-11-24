use std::path::Path;

use crate::{EntityEditorState, EntityScene};

use super::*;

const SCENE: &str = "editor-visibility-workshop";

fn scene(session: &EditSession) -> &EntityScene {
    session
        .inspect_scene(SCENE)
        .unwrap()
        .scene
        .entities()
        .unwrap()
}

#[test]
fn editor_state_edits_are_sparse_and_survive_history_and_manifest_round_trips() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&path)?;
    let original = session.manifest_json()?;
    let target = "front-beacon";
    let set = |entity: &str, state| EditCommand::SetEntityEditorState {
        scene: SCENE.into(),
        entity: entity.into(),
        state,
    };
    assert_eq!(
        scene(&session)
            .editor_hidden_ids()?
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>(),
        ["hidden-assembly", "side-marker"].into_iter().collect()
    );
    assert!(
        session
            .execute(set("unknown", EntityEditorState::default()))
            .is_err()
    );
    assert!(serde_json::from_str::<EditCommand>(
        r#"{"command":"set_entity_editor_state","scene":"editor-visibility-workshop","entity":"front-beacon","state":{"hidden":true}}"#,
    ).is_err());
    assert!(!session.can_undo());
    assert_eq!(session.manifest_json()?, original);
    let hidden = EntityEditorState {
        locked: false,
        hidden: true,
    };
    session.execute(set(target, hidden))?;
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(scene(&reopened).editor_state(target), hidden);
    assert_eq!(scene(&reopened).entities, scene(&session).entities);
    session.execute(set(target, hidden))?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    session.execute(EditCommand::DeleteEntity {
        scene: SCENE.into(),
        entity: target.into(),
    })?;
    assert_eq!(
        scene(&session).editor_state(target),
        EntityEditorState::default()
    );
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, saved);
    Ok(())
}

#[test]
fn export_removes_editor_states_from_the_standalone_manifest() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut project = Project::load(&path)?;
    let index = project.scene_index(Some(SCENE))?;
    let manifest = project
        .export_manifest()?
        .context("expected packaged manifest")?;
    let packaged = Project::read_manifest(manifest.as_slice())?;
    let source = project.scenes[index].entities().unwrap();
    let target = packaged.scenes[index].entities().unwrap();
    assert!(source.editor_state("front-beacon").locked);
    assert!(source.editor_state("hidden-assembly").hidden);
    assert_eq!(source.entities, target.entities);
    assert!(target.editor_states.is_empty());
    Ok(())
}
