use super::*;

#[test]
fn goal_setup_keeps_both_restart_buttons_clickable_when_hints_are_on() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_goal_editor(root.path(), 2)?;
    let document = AssetId::parse("ui/shared")?;
    let mut original = restart_node(1)?;
    original.visible_if = Some(zeph_ui::ToggleSetting::ControlHints);
    editor.session.execute(EditCommand::EditRuntimeUi {
        document: document.clone(),
        operation: RuntimeUiEdit::AddWidget {
            node: original.clone(),
        },
    })?;
    let before = editor.session.manifest_json()?;
    editor.open_goal_setup(None)?;
    let mut setup = editor.goal_setup.take().unwrap();
    setup.restart = true;
    editor.apply_goal_setup(&setup)?;
    let hud = editor.session.project().runtime_ui(&document).unwrap();
    assert!(hud.nodes.contains(&original));
    let mut menu = zeph_ui::menu::Menu::new(hud.clone())?;
    menu.enable_host_actions();
    menu.layout([960.0, 540.0], [0.0; 4])?;
    menu.command(zeph_ui::menu::Command::Pause)?;
    for id in [1, 2] {
        let rect = menu
            .ui()
            .items()
            .iter()
            .find(|item| item.id == id)
            .unwrap()
            .rect;
        let center = std::array::from_fn(|i| f32::midpoint(rect.min[i], rect.max[i]));
        assert_eq!(menu.ui().hit_test(center), Some(id));
    }
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, before);
    Ok(())
}

pub(super) fn full_pause_editor(root: &Path) -> Result<Box<Editor>> {
    let mut editor = shared_goal_editor(root, 2)?;
    let mut node = restart_node(1)?;
    node.visible_if = Some(zeph_ui::ToggleSetting::ControlHints);
    node.layout.anchor = [zeph_ui::Anchor::Stretch; 2];
    node.layout.offset = [0.0; 2];
    editor.session.execute(EditCommand::EditRuntimeUi {
        document: AssetId::parse("ui/shared")?,
        operation: RuntimeUiEdit::AddWidget { node },
    })?;
    Ok(editor)
}

#[test]
fn goal_setup_cannot_cover_a_full_pause_control_and_allows_declining_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = full_pause_editor(root.path())?;
    let before = editor.session.manifest_json()?;
    editor.open_goal_setup(None)?;
    let mut setup = editor.goal_setup.take().unwrap();
    setup.restart = true;
    let error = editor.apply_goal_setup(&setup).unwrap_err();
    assert!(error.to_string().contains("Make room for Restart"));
    assert_eq!(editor.session.manifest_json()?, before);
    setup.restart = false;
    editor.apply_goal_setup(&setup)?;
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, before);
    Ok(())
}

#[test]
fn goal_setup_prefers_an_unconditional_restart_in_either_order() -> Result<()> {
    for conditional_first in [true, false] {
        let root = tempfile::tempdir()?;
        let mut editor = shared_goal_editor(root.path(), 2)?;
        for id in 1..=3 {
            let mut node = restart_node(id)?;
            if (id == 1) == conditional_first {
                node.visible_if = Some(zeph_ui::ToggleSetting::ControlHints);
            }
            node.disabled = id == 3;
            editor.session.execute(EditCommand::EditRuntimeUi {
                document: AssetId::parse("ui/shared")?,
                operation: RuntimeUiEdit::AddWidget { node },
            })?;
            let choices = editor.goal_ui_choices(&editor.session.project().scenes[0]);
            if id == 1 && conditional_first {
                assert!(choices.restart == Restart::RequiresHints);
                assert!(choices.restart_scope.is_some());
            } else {
                assert!(choices.restart == Restart::Available);
                assert!(choices.restart_scope.is_none());
            }
        }
    }
    Ok(())
}

fn hud_editor(root: &Path) -> Result<Box<Editor>> {
    install_goal_test_font(root)?;
    let path = root.join("project.json");
    let source = json!({
        "version":1,"title":"Trail","default_scene":"level",
        "scenes":[{"id":"level","title":"Trail","projection":"perspective",
            "background":[0,0,0],"geometry":{"type":"entities","entities":[],
                "gameplay_values":{"show":true,"note":"Open"}},
            "runtime_ui":{
                "document":"ui/hud","font":"texture/shaped-ui-font","shaped_font":true,
                "gameplay_visibility":[
                    {"widget":9,"variable":"show","visible_when":true},
                    {"widget":20,"variable":"show","visible_when":false},
                    {"widget":21,"variable":"show","visible_when":false}
                ],
                "gameplay_labels":[{"widget":15,"variable":"note","prefix":""}],
                "script_widgets":{"notice":7}
            }
        }],
        "runtime_ui_overrides":{"ui/hud":{"schema_version":3,"startup_layer":"hud","nodes":[
            {"id":1,"layer":"hud","kind":{"type":"panel"},"hidden":true},
            {"id":2,"parent":1,"kind":{"type":"panel"}},
            {"id":3,"parent":2,"kind":{"type":"label"},"text":"Hidden branch"},
            {"id":4,"layer":"hud","kind":{"type":"label"},"hidden":true},
            {"id":5,"layer":"hud","kind":{"type":"panel"},"disabled":true},
            {"id":6,"parent":5,"kind":{"type":"label"},"disabled":true,"text":"Status"},
            {"id":7,"layer":"hud","kind":{"type":"panel"},"hidden":true},
            {"id":8,"parent":7,"kind":{"type":"label"},"text":"Script"},
            {"id":9,"layer":"hud","kind":{"type":"panel"}},
            {"id":10,"parent":9,"kind":{"type":"label"},"text":"Toggle"},
            {"id":11,"layer":"hud","kind":{"type":"label"},"visible_if":"control_hints"},
            {"id":12,"layer":"hud","kind":{"type":"section","initially_open":false},
             "layout":{"flow":"column"},"text":"Details"},
            {"id":13,"parent":12,"kind":{"type":"label"},"text":"Inside"},
            {"id":14,"layer":"pause","kind":{"type":"label"}},
            {"id":15,"layer":"hud","kind":{"type":"label"}},
            {"id":16,"parent":5,"kind":{"type":"section","initially_open":false},
             "layout":{"flow":"column"},"text":"Locked"},
            {"id":17,"parent":16,"kind":{"type":"label"}},
            {"id":18,"parent":5,"kind":{"type":"section","initially_open":true},
             "layout":{"flow":"column"},"text":"Open"},
            {"id":19,"parent":18,"kind":{"type":"label"}},
            {"id":20,"parent":9,"kind":{"type":"label"}},
            {"id":23,"layer":"pause","kind":{"type":"panel"},"layout":{"flow":"row"}},
            {"id":24,"parent":23,"kind":{"type":"panel"}},
            {"id":25,"parent":24,"kind":{"type":"button","intent":"resume"},"text":"Resume",
             "layout":{"anchor":["end","end"],"size":[116,42],"offset":[-20,-20]}},
            {"id":21,"parent":23,"kind":{"type":"panel"}},
            {"id":22,"parent":21,"kind":{"type":"button","intent":{"host_action":{"id":"scene/restart"}}}}
        ]}}
    });
    fs::write(&path, serde_json::to_vec(&source)?)?;
    let (document, session) = Document::load(&path)?;
    let mut editor = Box::new(Editor::from_session(session, root, None));
    editor.document = Some(document);
    editor.invoke_action(FIRST_PERSON_RIG, None)?;
    Ok(editor)
}

#[test]
fn goal_setup_does_not_count_a_gameplay_hidden_restart_as_unconditional() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = hud_editor(root.path())?;
    let choices = editor.goal_ui_choices(&editor.session.project().scenes[0]);
    assert!(choices.restart == Restart::Gameplay);
    let restart = choices.restart_widget.unwrap();
    editor.open_goal_setup(None)?;
    let mut setup = editor.goal_setup.take().unwrap();
    setup.restart = true;
    editor.apply_goal_setup(&setup)?;
    let hud = editor
        .session
        .project()
        .runtime_ui(&AssetId::parse("ui/hud")?)
        .unwrap();
    let mut menu = zeph_ui::menu::Menu::new(hud.clone())?;
    menu.enable_host_actions();
    menu.set_runtime_hidden(&[20, 21]);
    menu.layout([960.0, 600.0], [0.0; 4])?;
    menu.command(zeph_ui::menu::Command::Pause)?;
    assert_eq!(menu.ui().hit_test([882.0, 559.0]), Some(25));
    assert!(
        menu.ui()
            .items()
            .iter()
            .any(|item| item.id == restart && item.enabled)
    );
    Ok(())
}

#[test]
fn goal_setup_offers_renderable_labels_and_marks_conditional_branches() -> Result<()> {
    let root = tempfile::tempdir()?;
    let editor = hud_editor(root.path())?;
    let scene = &editor.session.project().scenes[0];
    let choices = editor.goal_ui_choices(scene);
    let ids: Vec<_> = choices.labels.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [6, 8, 10, 11, 13, 19]);
    assert_eq!(choices.labels[0].1, "Status (#6)");
    for (_, name) in &choices.labels[1..] {
        assert!(name.contains("conditional"), "{name}");
    }
    Ok(())
}

#[test]
fn goal_setup_rechecks_hidden_label_before_editing_the_scene() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = hud_editor(root.path())?;
    editor.open_goal_setup(None)?;
    let mut setup = editor.goal_setup.take().unwrap();
    let before = editor.session.manifest_json()?;
    let history = editor.session.undo_history().count();
    for id in [3, 4, 14, 15, 17, 20] {
        setup.label = Some(id);
        assert!(editor.apply_goal_setup(&setup).is_err(), "widget {id}");
        assert_eq!(editor.session.manifest_json()?, before);
        assert_eq!(editor.session.undo_history().count(), history);
    }
    setup.label = Some(8);
    editor.apply_goal_setup(&setup)?;
    let scene = &editor.session.project().scenes[0];
    assert_eq!(
        scene.hud_gameplay_label(8).unwrap().variable,
        "finish_status"
    );
    assert_eq!(scene.script_widget_name(7), Some("notice"));
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, before);
    Ok(())
}

#[test]
fn goal_setup_cannot_replace_a_disconnected_hud_after_choosing_a_label() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_goal_editor(root.path(), 2)?;
    editor.session.execute(EditCommand::SetSceneRuntimeUiMode {
        scene: "garden".into(),
        mode: RuntimeUiMode::Override,
    })?;
    editor.open_goal_setup(None)?;
    let mut setup = editor.goal_setup.take().unwrap();
    setup.label = Some(6);
    editor
        .session
        .execute(EditCommand::SetDefaultRuntimeUi { source_scene: None })?;
    let before = editor.session.manifest_json()?;
    let history = editor.session.undo_history().count();
    assert!(editor.apply_goal_setup(&setup).is_err());
    assert_eq!(editor.session.manifest_json()?, before);
    assert_eq!(editor.session.undo_history().count(), history);
    Ok(())
}
