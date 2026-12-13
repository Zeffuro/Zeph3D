use egui::accesskit::{NodeId, Role};
use serde_json::json;

use super::*;

fn pair() -> anyhow::Result<(tempfile::TempDir, Editor)> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    let mut scene: serde_json::Value = serde_json::from_str(MANIFEST)?;
    let entities = scene["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .unwrap();
    entities.push(json!({"id":"exit","name":"Exit","visual":{"type":"cube"}}));
    let fields = &mut entities[0]["components"][0]["fields"];
    fields["script_property/script/motion/backup"] = json!({"type":"entity","value":"exit"});
    fields["script_property/script/motion/target"] = json!({"type":"entity","value":"beacon"});
    fs::write(root.join("project.json"), serde_json::to_vec(&scene)?)?;
    fs::create_dir_all(root.join("assets/script"))?;
    fs::write(
        root.join("assets/script/motion.luau"),
        r#"--@property {"name":"target","type":"number","default":1}
return function() return {} end"#,
    )?;
    let (document, session) = Document::load(root)?;
    let mut editor = Editor::from_session(session, root, None);
    editor.document = Some(document);
    Ok((project, editor))
}

fn actions(output: egui::FullOutput) -> Vec<(NodeId, String)> {
    let mut nodes = output.platform_output.accesskit_update.unwrap().nodes;
    nodes.retain(|(_, node)| {
        node.role() == Role::Button && node.label().is_some_and(|label| label.starts_with("Clear"))
    });
    nodes.sort_by(|(_, a), (_, b)| a.bounds().unwrap().y0.total_cmp(&b.bounds().unwrap().y0));
    nodes
        .into_iter()
        .map(|(id, node)| (id, node.label().unwrap().to_owned()))
        .collect()
}

fn key(key: egui::Key) -> Vec<egui::Event> {
    [true, false]
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
        .to_vec()
}

#[test]
fn clear_actions_identify_each_saved_reference_even_when_truncated() -> anyhow::Result<()> {
    let (_project, mut editor) = pair()?;
    let context = egui::Context::default();
    context.enable_accesskit();
    let original = editor.session.manifest_json()?;
    click(&context, &mut editor, "Search properties");
    draw(
        &context,
        &mut editor,
        vec![egui::Event::Text("Unused entity references".into())],
    );
    for width in [380.0, 175.0] {
        draw_at_width(&context, &mut editor, Vec::new(), width);
        let output = draw_at_width(&context, &mut editor, Vec::new(), width);
        let clear = position(&output, "Clear").expect("visible Clear button");
        assert!(clear.x < width && clear.y < 850.0, "{width}: {clear:?}");
        let buttons = actions(output);
        assert_eq!(buttons.len(), 2);
        assert_eq!(
            buttons[0].1,
            "Clear entity reference backup (script/motion, exit)"
        );
        assert_eq!(
            buttons[1].1,
            "Clear entity reference target (script/motion, beacon)"
        );
    }
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn clearing_one_reference_by_keyboard_does_not_arm_its_neighbor() -> anyhow::Result<()> {
    let (_project, mut editor) = pair()?;
    let context = egui::Context::default();
    context.enable_accesskit();
    let original = editor.session.manifest_json()?;
    let backup = "script_property/script/motion/backup";
    let target = "script_property/script/motion/target";
    let beacon = authored(&editor, target).unwrap();
    let buttons = actions(draw(&context, &mut editor, Vec::new()));
    assert_eq!(buttons.len(), 2);
    let focused = || context.memory(|m| m.focused().map(|id| id.accesskit_id()));
    for _ in 0..80 {
        if focused() == Some(buttons[0].0) {
            break;
        }
        draw(&context, &mut editor, key(egui::Key::Tab));
    }
    assert_eq!(focused(), Some(buttons[0].0));
    draw(&context, &mut editor, Vec::new());
    draw(&context, &mut editor, key(egui::Key::Enter));
    assert_eq!(authored(&editor, backup), None);
    let remaining = actions(draw(&context, &mut editor, Vec::new()));
    assert_eq!(remaining.len(), 1);
    let after_clear = focused();
    draw(&context, &mut editor, key(egui::Key::Enter));
    assert_eq!(authored(&editor, target), Some(beacon));
    assert_ne!(after_clear, Some(remaining[0].0));
    assert_eq!(remaining[0], buttons[1]);
    assert_eq!(editor.session.undo_history().len(), 1);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn clear_actions_include_the_kind_and_source_of_unassigned_references() -> anyhow::Result<()> {
    let (_project, mut editor) = pair()?;
    for (name, value) in [
        ("mesh", ScriptValue::Asset(None)),
        ("pickup", ScriptValue::Prefab(None)),
        ("target", ScriptValue::Entity(None)),
    ] {
        editor.apply_edit(EditCommand::SetEntityProperty {
            scene: "lab".into(),
            entities: vec!["actor".into()],
            property: EntityPropertyEdit::Component {
                component: LUAU_SCRIPT_ID.into(),
                property: format!("script_property/script/previous/{name}"),
                value: Some(ComponentValue::Script(value)),
            },
        })?;
    }
    let context = egui::Context::default();
    context.enable_accesskit();
    click(&context, &mut editor, "Search properties");
    draw(
        &context,
        &mut editor,
        vec![egui::Event::Text("previous".into())],
    );
    let visible = actions(draw(&context, &mut editor, Vec::new()));
    assert_eq!(visible.len(), 3);
    assert_eq!(
        visible[0].1,
        "Clear entity reference target (script/previous, Unset)"
    );
    assert_eq!(
        visible[1].1,
        "Clear asset reference mesh (script/previous, Unset)"
    );
    assert_eq!(
        visible[2].1,
        "Clear prefab reference pickup (script/previous, Unset)"
    );
    Ok(())
}
