use super::{EditCommand, Event, Key, Replay, SCENE, egui, position, scene_entities};
use crate::editor::workbench_inspector::property_number_text;

const PREFAB: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"workshop",
    "prefabs":{"stand":{"version":1,"entities":[
        {"id":"cube","name":"Cube","visual":{"type":"cube"},
         "transform":{"translation":[1.2345679,2,3]},
         "components":[{"type":"zeph/visual-offset","version":1,"fields":{"x":4.876543}},
                       {"type":"zeph/visual-yaw","version":1,"fields":{"yaw":37.5}}]}
    ]}},
    "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"left","name":"Instance"}],
                    "prefab_instances":[{"anchor":"left","prefab":"stand"}]}}]
}"#;

#[test]
fn untouched_inspector_transform_number_keeps_the_inherited_value() -> anyhow::Result<()> {
    exercise_numeric_focus("Translation X", 1.234_567_9, None)
}

#[test]
fn untouched_inspector_component_number_keeps_the_inherited_value() -> anyhow::Result<()> {
    exercise_numeric_focus("Visual Offset X", 4.876_543, Some("visual offset"))
}

#[test]
fn untouched_inspector_component_number_preserves_fractional_range_endpoint() {
    let minimum = f64::from(0.1_f32);
    let range = minimum..=10.0;
    let formatter = egui::style::NumberFormatter::new(|_, _| "0.1".into());
    assert!(!range.contains(&0.1));
    assert_eq!(
        property_number_text(&formatter, minimum, 1..=4, Some(&range)).parse::<f64>(),
        Ok(minimum)
    );
}

#[test]
fn focused_inspector_component_number_exposes_help_units_and_prefab_origin() -> anyhow::Result<()> {
    let mut replay = prefab_inspector(Some("visual yaw"))?;
    let original = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    let history = replay.editor.session.undo_history().count();

    let focused = focus_number(&mut replay, "Yaw", 37.5);
    let update = replay
        .draw(vec![])
        .platform_output
        .accesskit_update
        .unwrap();
    assert_eq!(update.focus, focused);
    let node = update.nodes.iter().find(|(id, _)| *id == focused).unwrap();
    let description = node
        .1
        .description()
        .expect("focused Yaw needs a description");
    assert!(description.contains("Turn the model around its local Y axis."));
    assert!(description.contains("degrees"));
    assert!(description.contains("This property follows its prefab source."));

    replay.press(Key::Tab);
    replay.draw(vec![]);
    assert_eq!(replay.editor.session.manifest_json()?, original);
    assert_eq!(replay.editor.session.revision(), revision);
    assert_eq!(replay.editor.session.undo_history().count(), history);
    assert!(!replay.editor.session.is_dirty());
    Ok(())
}

fn prefab_inspector(search: Option<&str>) -> anyhow::Result<Replay> {
    let mut replay = Replay::from_manifest(PREFAB)?;
    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    let member = scene
        .entities
        .iter()
        .find(|entity| scene.prefab_member(&entity.id).is_some())
        .unwrap()
        .id
        .clone();
    assert!(
        replay
            .editor
            .entities
            .select_entity(SCENE, scene, Some(&member), false)
    );
    replay.context.enable_accesskit();
    if let Some(search) = search {
        replay.click("Search properties");
        replay.draw(vec![Event::Text(search.to_owned())]);
    }
    Ok(replay)
}

fn exercise_numeric_focus(label: &str, value: f32, search: Option<&str>) -> anyhow::Result<()> {
    let mut replay = prefab_inspector(search)?;
    let original = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    let history = replay.editor.session.undo_history().count();

    focus_number(&mut replay, label, value);
    replay.press(Key::Tab);
    replay.draw(vec![]);
    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    assert_eq!(
        replay.editor.session.revision(),
        revision,
        "Leaving {label} without typing committed an edit"
    );
    assert_eq!(replay.editor.session.manifest_json()?, original);
    assert!(scene.prefab_instances[0].overrides.is_empty());
    assert!(!replay.editor.session.is_dirty());
    assert_eq!(replay.editor.session.undo_history().count(), history);

    if search.is_none() {
        const ERROR: &str = "Enter a finite number";
        focus_number(&mut replay, label, value);
        replay.draw(vec![Event::Text("bad".to_owned())]);
        replay.press(Key::Enter);
        assert!(position(&replay.draw(vec![]), ERROR).is_some());
        focus_number(&mut replay, label, value);
        replay.draw(vec![Event::Text(value.to_string())]);
        replay.press(Key::Enter);
        assert!(position(&replay.draw(vec![]), ERROR).is_none());
        assert_eq!(replay.editor.session.manifest_json()?, original);
        assert_eq!(replay.editor.session.undo_history().count(), history);
    }

    focus_number(&mut replay, label, value);
    replay.draw(vec![Event::Text("1.75".to_owned())]);
    replay.press(Key::Enter);
    assert_eq!(replay.editor.session.revision(), revision + 1);
    assert_eq!(replay.editor.session.undo_history().count(), history + 1);
    assert!(
        !scene_entities(&replay.editor.session, SCENE)
            .unwrap()
            .prefab_instances[0]
            .overrides
            .is_empty()
    );
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, original);
    Ok(())
}

fn focus_number(replay: &mut Replay, label: &str, value: f32) -> egui::accesskit::NodeId {
    let target = replay
        .draw(vec![])
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .into_iter()
        .find(|(_, node)| {
            node.role() == egui::accesskit::Role::SpinButton
                && node.numeric_value() == Some(f64::from(value))
        })
        .unwrap_or_else(|| panic!("Missing {label} spinner"))
        .0;
    for _ in 0..50 {
        if replay
            .context
            .memory(|memory| memory.focused().map(|id| id.accesskit_id()))
            == Some(target)
        {
            replay.draw(vec![]);
            return target;
        }
        replay.press(Key::Tab);
    }
    panic!("Tab did not reach {label}");
}
