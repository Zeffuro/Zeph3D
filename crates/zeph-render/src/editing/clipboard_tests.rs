use std::path::Path;

use super::*;
use crate::{EntityClipboard, EntityEditorState};

const SOURCE: &str = "prefab-workshop";
const DESTINATION: &str = "entity-workshop";

#[test]
fn clipboard_round_trip_preserves_linked_branches_and_rejects_mismatches() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&path)?;
    let instance = "right-display";
    let member = session
        .inspect_scene(SOURCE)?
        .scene
        .entities()
        .unwrap()
        .entities
        .iter()
        .find(|row| row.name == "Raised Beacon")
        .unwrap()
        .id
        .clone();
    let flags = EntityEditorState {
        hidden: true,
        locked: false,
    };
    session.execute(EditCommand::SetEntityEditorState {
        scene: SOURCE.into(),
        entity: member.clone(),
        state: flags,
    })?;
    let emitter = crate::ParticleEmitterSettings {
        seed: 82,
        ..Default::default()
    };
    session.execute(EditCommand::SetParticleEmitter {
        scene: SOURCE.into(),
        entity: member.clone(),
        emitter: Some(emitter),
    })?;
    let original = session.manifest_json()?;
    let clipboard = session.copy_entities(SOURCE, &[instance.into(), member.clone()])?;
    assert_eq!(session.manifest_json()?, original);
    let text = clipboard.to_text()?;
    assert!(EntityClipboard::from_text("regular text").is_err());
    assert!(
        EntityClipboard::from_text(&text.replacen("\"version\":1", "\"version\":2", 1)).is_err()
    );
    let clipboard = EntityClipboard::from_text(&text)?;

    let paste = |scene: &str, parent: &str| EditCommand::PasteEntities {
        scene: scene.into(),
        parent: Some(parent.into()),
        clipboard: Box::new(clipboard.clone()),
    };
    let revision = session.revision();
    assert!(session.execute(paste(DESTINATION, "missing")).is_err());
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, original);
    session.execute(paste(DESTINATION, "assembly"))?;
    let target = session
        .inspect_scene(DESTINATION)?
        .scene
        .entities()
        .unwrap();
    let pasted = target
        .entities
        .iter()
        .find(|row| row.id == instance)
        .unwrap();
    assert_eq!(pasted.parent.as_deref(), Some("assembly"));
    assert_eq!(target.editor_state(&member), flags);
    assert_eq!(target.particle_emitters[&member], emitter);
    assert_eq!(target.prefab_member(&member).unwrap().anchor, instance);
    assert!(
        target
            .entities
            .iter()
            .any(|row| row.id == member && row.name == "Raised Beacon")
    );
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(reopened.manifest_json()?, saved);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, original);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);

    let mut different: serde_json::Value = serde_json::from_slice(&original)?;
    different["prefabs"]["beacon-stand"]["entities"][0]["name"] = "Different stand".into();
    let bytes = serde_json::to_vec(&different)?;
    let mut mismatched = EditSession::read_manifest(bytes.as_slice())?;
    let before = mismatched.manifest_json()?;
    let error = mismatched
        .execute(paste(DESTINATION, "assembly"))
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("different prefab"),
        "{error:#}"
    );
    assert_eq!(mismatched.manifest_json()?, before);
    assert!(!mismatched.can_undo());
    Ok(())
}
