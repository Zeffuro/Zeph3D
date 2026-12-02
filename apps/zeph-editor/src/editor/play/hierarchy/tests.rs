use anyhow::Result;
use serde_json::json;
use zeph_render::editing::EditSession;

use super::super::{Command, Editor, Session};
use crate::editor::profiler::LogLocation;

#[test]
fn play_hierarchy_keeps_same_named_entities_scoped_to_their_scene() -> Result<()> {
    let scene = |id: &str, state: &str| {
        json!({"id": id, "title": id, "background": [0, 0, 0], "geometry": {
            "type": "entities", "entities": [
                {"id": "shared", "name": state, "components": [{
                    "type": "zeph/behavior-state-machine", "version": 1,
                    "fields": {"initial": state, "states": [{"name": state}], "transitions": []}
                }]},
                {"id": "second", "name": "Second"}
            ]
        }})
    };
    let manifest = json!({"version": 1, "title": "Relay", "default_scene": "north",
        "scenes": [scene("north", "Listening"), scene("south", "Reporting")]});
    let folder = tempfile::tempdir()?;
    let document = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let mut editor = Editor::from_session(document, folder.path(), None);
    let location = |scene: &str, entity: &str| LogLocation {
        scene: scene.to_owned(),
        entity: entity.to_owned(),
    };
    editor.select_console_entity(location("north", "second"))?;
    let tabs = editor.open_scene_tabs().to_vec();
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    assert_eq!(editor.inspected_hierarchy().selected(), Some("second"));
    editor.select_console_entity(location("north", "shared"))?;
    assert_eq!(editor.inspected_hierarchy().selected(), Some("shared"));
    assert_eq!(editor.authored_hierarchy().selected(), Some("second"));

    editor.install_play_session(Session::new(editor.session.project(), 1, None)?);
    editor.select_console_entity(location("south", "shared"))?;
    let play = editor.play.session.as_ref().unwrap();
    let id = editor.inspected_hierarchy().selected().unwrap();
    assert_eq!(
        play.renderer.behavior_machine_status(id).unwrap().0,
        "Reporting"
    );
    assert!(
        editor
            .select_console_entity(location("north", "shared"))
            .is_err()
    );
    editor.select_console_entity(location("south", "second"))?;
    editor.install_play_session(Session::new(editor.session.project(), 1, None)?);
    assert_eq!(editor.inspected_hierarchy().selected(), Some("second"));
    editor.select_console_entity(location("south", "shared"))?;
    editor.change_play(Command::Stop)?;

    assert_eq!(editor.selected, "north");
    assert_eq!(editor.entities.selected(), Some("second"));
    assert_eq!(editor.open_scene_tabs(), tabs);
    assert!(!editor.session.is_dirty());
    Ok(())
}
