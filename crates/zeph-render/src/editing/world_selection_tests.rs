use serde_json::{Value, json};
use zeph_input::{Action, ActionMap, ActionName, Binding, Context, Control, Key};

use super::{EditCommand, EditSession, EntityPropertyEdit, Result};
use crate::{
    WorldSelectionSettings,
    components::{ComponentValue, WORLD_SELECTABLE_ID},
};

const LEGACY: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"main",
    "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"target","name":"Target"}]}}]
}"#;

#[test]
fn world_selection_settings_validate_input_references_and_preserve_undo_and_save() -> Result<()> {
    let mut session = EditSession::read_manifest(LEGACY)?;
    let current = |session: &EditSession| {
        session.project().scenes[0]
            .entities()
            .unwrap()
            .world_selection
    };
    let original = session.manifest_json()?;
    let json: Value = serde_json::from_slice(&original)?;
    assert!(
        json["scenes"][0]["geometry"]
            .get("world_selection")
            .is_none()
    );
    let settings = WorldSelectionSettings {
        next: ActionName::new("world_next")?,
        previous: ActionName::new("world_previous")?,
        activate: ActionName::new("world_activate")?,
    };
    let command = |settings| EditCommand::SetWorldSelection {
        scene: "main".into(),
        settings,
    };
    assert!(session.execute(command(Some(settings))).is_err());
    assert!(!session.can_undo());

    let names = [settings.next, settings.previous, settings.activate];
    let mut map = ActionMap::default();
    map.named_actions.extend(names);
    map.bindings.extend(
        names
            .into_iter()
            .zip([Key::N, Key::P, Key::Y])
            .map(|(name, key)| Binding {
                action: Action::Named(name),
                context: Context::Gameplay,
                control: Control::Keyboard(key),
                modifiers: Default::default(),
            }),
    );
    session.execute(EditCommand::SetInputMap { map: map.clone() })?;
    let unconfigured = session.manifest_json()?;
    let duplicate = WorldSelectionSettings {
        activate: settings.next,
        ..settings
    };
    assert!(session.execute(command(Some(duplicate))).is_err());
    assert!(
        session
            .execute_for_scene(command(Some(settings)), "main")?
            .entities
    );
    assert_eq!(current(&session), Some(settings));
    let configured = session.manifest_json()?;
    let revision = session.revision();

    map.bindings.last_mut().unwrap().context = Context::Menu;
    assert!(session.execute(EditCommand::SetInputMap { map }).is_err());
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, configured);

    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, unconfigured);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, configured);
    let mut reopened = EditSession::read_manifest(configured.as_slice())?;
    assert_eq!(current(&reopened), Some(settings));
    reopened.execute(command(None))?;
    assert_eq!(reopened.manifest_json()?, unconfigured);

    let mut invalid: Value = serde_json::from_slice(&configured)?;
    invalid["scenes"][0]["geometry"]["world_selection"]["activate"] = json!("missing_action");
    let invalid = serde_json::to_vec(&invalid)?;
    assert!(EditSession::read_manifest(invalid.as_slice()).is_err());
    Ok(())
}

#[test]
fn world_selectable_component_applies_integer_order_and_rolls_back_invalid_edits() -> Result<()> {
    let mut session = EditSession::read_manifest(LEGACY)?;
    let edit = |property| EditCommand::SetEntityProperty {
        scene: "main".into(),
        entities: vec!["target".into()],
        property,
    };
    session.execute(edit(EntityPropertyEdit::ComponentPresence {
        component: WORLD_SELECTABLE_ID.into(),
        present: true,
    }))?;
    let order = |session: &EditSession| {
        session.project().scenes[0].entities().unwrap().entities[0]
            .components
            .world_selection_order()
    };
    assert_eq!(order(&session), Some(0));
    let change_order = |number| {
        edit(EntityPropertyEdit::Component {
            component: WORLD_SELECTABLE_ID.into(),
            property: "order".into(),
            value: Some(ComponentValue::Number(number)),
        })
    };
    session.execute(change_order(-3.0))?;
    let authored = session.manifest_json()?;
    let revision = session.revision();
    for invalid in [0.5, 10_001.0] {
        assert!(session.execute(change_order(invalid)).is_err());
        assert_eq!(session.revision(), revision);
        assert_eq!(session.manifest_json()?, authored);
    }
    session.execute(EditCommand::Undo {})?;
    assert_eq!(order(&session), Some(0));
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, authored);
    assert_eq!(
        order(&EditSession::read_manifest(authored.as_slice())?),
        Some(-3)
    );
    Ok(())
}
