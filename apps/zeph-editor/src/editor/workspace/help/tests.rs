use super::*;
use crate::editor::Editor;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use zeph_render::editing::EditSession;

#[test]
fn workflow_help_searches_bundled_topics_and_opens_the_matching_tool() {
    assert!(TOPICS.iter().all(|topic| !topic.summary().is_empty()));
    assert!(TOPICS.iter().any(|topic| topic.matches("fullscreen menu")));
    assert!(TOPICS.iter().any(|topic| topic.matches("hot reload")));
    assert!(TOPICS.iter().any(|topic| topic.matches("third person")));
    assert!(TOPICS[0].summary().contains("File > Close Project"));
    assert!(TOPICS.iter().all(|topic| !topic.summary().contains('→')));

    for (query, expected) in [
        ("WaSd movement", Destination::InputMap),
        ("KeYboard shortcuts", Destination::Shortcuts),
        ("import model", Destination::Panel(Panel::Assets)),
        ("reimport model", Destination::SourceChanges),
        ("make prefab", Destination::CapturePrefab),
        ("capture_prefab", Destination::CapturePrefab),
        ("place prefab", Destination::Panel(Panel::Prefabs)),
        ("instantiate_prefab", Destination::Panel(Panel::Prefabs)),
        ("HUD", Destination::RuntimeUi),
        ("set_hud_gameplay_label", Destination::HudBinding),
        ("bind hud label", Destination::HudBinding),
        ("trigger", Destination::TriggerEvents),
        ("export", Destination::Panel(Panel::Export)),
        (
            "write gameplay in rust",
            Destination::Panel(Panel::ScriptEditor),
        ),
    ] {
        check_workflow_destination(query, expected);
    }
}

#[test]
fn workflow_help_accepts_plain_navigation_keys_and_opens_the_manual_from_projects() {
    let context = egui::Context::default();
    let mut help = Help::default();
    help.open(&context);
    let frame = |help: &mut Help, events, project_open| {
        let mut destination = None;
        let output = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 620.0))),
                events,
                ..Default::default()
            },
            |ui| destination = help.show(ui.ctx(), project_open, false, std::iter::empty(), None),
        );
        (destination, output)
    };
    let rect = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
    };
    let key = |key, modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    frame(&mut help, vec![], true);
    frame(&mut help, vec![Event::Text("trigger".into())], true);
    let (_, modified) = frame(&mut help, vec![key(Key::ArrowDown, Modifiers::SHIFT)], true);
    assert!(rect(&modified, "Open Trigger events").is_some());
    let (_, moved) = frame(&mut help, vec![key(Key::ArrowDown, Modifiers::NONE)], true);
    assert!(rect(&moved, "Open Gameplay text").is_some());
    frame(&mut help, vec![key(Key::ArrowUp, Modifiers::NONE)], true);
    let (action, _) = frame(&mut help, vec![key(Key::Enter, Modifiers::CTRL)], true);
    assert_eq!(action, None);
    let (action, _) = frame(&mut help, vec![key(Key::Enter, Modifiers::NONE)], true);
    assert_eq!(action, Some(Destination::TriggerEvents));
    assert!(!help.is_open());

    help.open(&context);
    frame(&mut help, vec![], false);
    frame(&mut help, vec![Event::Text("trigger".into())], false);
    let (action, output) = frame(&mut help, vec![key(Key::Enter, Modifiers::NONE)], false);
    assert_eq!(action, None);
    assert!(help.is_open());
    let point = rect(&output, "Read manual")
        .expect("manual link on Projects screen")
        .center();
    let click = |pressed| Event::PointerButton {
        pos: point,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
        pressed,
    };
    frame(
        &mut help,
        vec![Event::PointerMoved(point), click(true)],
        false,
    );
    let (action, output) = frame(&mut help, vec![click(false)], false);
    assert_eq!(action, None);
    assert!(output.platform_output.commands.iter().any(|command| {
        matches!(command, egui::OutputCommand::OpenUrl(url)
            if url.url == "https://zeffuro.github.io/Zeph3D/manual/editor-help.html#connect-a-trigger-to-a-hud-label")
    }));
}

fn check_workflow_destination(query: &str, expected: Destination) {
    let context = egui::Context::default();
    let mut help = Help::default();
    let mut destination = None;
    let mut frame = |events, project_open| {
        context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 620.0))),
                events,
                ..Default::default()
            },
            |ui| {
                if Help::shortcut(ui) {
                    help.open(ui.ctx());
                }
                destination = help.show(ui.ctx(), project_open, false, std::iter::empty(), None);
            },
        )
    };
    let key = Event::Key {
        key: Key::F1,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame(vec![key], true);
    frame(vec![], true);
    let open_label = expected.label();
    let find_open = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == open_label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
    };
    let projects = frame(vec![Event::Text(query.into())], false);
    assert!(find_open(&projects).is_none());
    frame(vec![], true);
    let editor = frame(vec![], true);
    let pos = find_open(&editor).expect("search offers the destination in a project");
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(pos), button(true)], true);
    frame(vec![button(false)], true);
    assert_eq!(destination, Some(expected));
    assert!(!help.is_open());
}

#[test]
fn workflow_help_finds_and_reopens_a_hidden_dock() -> anyhow::Result<()> {
    for (query, panel) in [
        ("Inspector", Panel::Inspector),
        ("trigger", Panel::SceneSettings),
        ("make prefab", Panel::Hierarchy),
        ("place prefab", Panel::Prefabs),
    ] {
        check_hidden_dock(query, panel)?;
    }
    Ok(())
}

#[test]
fn workflow_help_opens_a_prefab_draft_for_the_current_selection() -> anyhow::Result<()> {
    let session = EditSession::read_manifest(
        &br#"{
        "version":1,"title":"Prefab workflow","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"sign","name":"Trail sign"}]}}]
    }"#[..],
    )?;
    let root = tempfile::tempdir()?;
    let editor = Editor::from_session(session, root.path(), None);
    let mut app = EditorApp::from_editor(editor, root.path(), None);
    assert_eq!(app.editor.entities.selected(), Some("sign"));
    let revision = app.editor.session.revision();
    let context = egui::Context::default();
    app.help.open(&context);
    let frame = |app: &mut EditorApp, events| {
        context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 620.0))),
                events,
                ..Default::default()
            },
            |ui| {
                if app.help.is_open() {
                    app.show_help(ui.ctx());
                } else {
                    app.editor.show_prefab_capture(ui.ctx());
                }
            },
        )
    };
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let has_label = |output: egui::FullOutput, label: &str| {
        output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text() == label)
        })
    };
    frame(&mut app, vec![]);
    frame(&mut app, vec![Event::Text("make prefab".into())]);
    frame(&mut app, vec![key(Key::Enter)]);
    assert!(!app.help.is_open());
    frame(&mut app, vec![]);
    let draft = frame(&mut app, vec![]);
    assert!(has_label(draft, "Save as Prefab"));
    assert!(app.editor.session.prefabs().is_empty());
    frame(&mut app, vec![key(Key::Escape)]);
    assert!(!has_label(frame(&mut app, vec![]), "Save as Prefab"));
    assert_eq!(app.editor.entities.selected(), Some("sign"));
    assert_eq!(app.editor.session.revision(), revision);
    assert!(!app.editor.session.is_dirty());
    Ok(())
}

#[test]
fn workflow_help_opens_the_chosen_triggers_controls_without_editing_the_scene() -> anyhow::Result<()>
{
    let mut manifest: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../startup/project/character_starter/project.json"
    ))?;
    manifest["title"] = serde_json::json!("Third Person");
    let session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let root = tempfile::tempdir()?;
    let editor = Editor::from_session(session, root.path(), None);
    let mut app = EditorApp::from_editor(editor, root.path(), None);
    app.set_panel_visible(Panel::Inspector, false)?;
    let original_selection = app.editor.entities.selected().map(str::to_owned);
    assert_ne!(original_selection.as_deref(), Some("first-trigger"));
    assert_ne!(original_selection.as_deref(), Some("second-trigger"));
    let revision = app.editor.session.revision();
    let context = egui::Context::default();
    app.help.open(&context);

    let frame = |app: &mut EditorApp, events| {
        context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0))),
                events,
                ..Default::default()
            },
            |ui| app.show_help(ui.ctx()),
        )
    };
    let click = |app: &mut EditorApp, output: &egui::FullOutput, label: &str| {
        let pos = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing control: {label}"));
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(app, vec![Event::PointerMoved(pos), button(true)]);
        frame(app, vec![button(false)])
    };
    frame(&mut app, vec![]);
    frame(&mut app, vec![Event::Text("trigger".into())]);
    let no_choice = frame(
        &mut app,
        vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(app.help.is_open());
    assert_eq!(
        app.editor.entities.selected(),
        original_selection.as_deref()
    );

    click(&mut app, &no_choice, "Choose a trigger");
    let choices = frame(&mut app, vec![]);
    click(&mut app, &choices, "Start pad trigger");
    let chosen = frame(&mut app, vec![]);
    click(&mut app, &chosen, "Open Trigger events");
    assert!(!app.help.is_open());
    assert!(app.layout.panel_active(Panel::Inspector));
    assert_eq!(app.editor.entities.selected(), Some("first-trigger"));
    assert_eq!(app.editor.session.revision(), revision);
    assert!(!app.editor.session.is_dirty());
    Ok(())
}

fn check_hidden_dock(query: &str, panel: Panel) -> anyhow::Result<()> {
    let session = EditSession::read_manifest(
        &br#"{
            "version":1,"title":"Docks","default_scene":"main",
            "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","entities":[]}}]
        }"#[..],
    )?;
    let root = tempfile::tempdir()?;
    let editor = Editor::from_session(session, root.path(), None);
    let mut app = EditorApp::from_editor(editor, root.path(), None);
    app.set_panel_visible(panel, false)?;
    let context = egui::Context::default();
    app.help.open(&context);

    let open_label = Destination::Panel(panel).label();
    let find_open = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == open_label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
    };
    let mut frame = |events, launcher| {
        context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 620.0))),
                events,
                ..Default::default()
            },
            |ui| {
                if launcher {
                    app.help.show_projects(ui.ctx());
                } else {
                    app.show_help(ui.ctx());
                }
            },
        )
    };
    frame(vec![], true);
    frame(vec![], true);
    assert!(find_open(&frame(vec![Event::Text(query.into())], true)).is_none());
    frame(vec![], false);
    let pos = find_open(&frame(vec![], false)).expect("search offers the hidden dock");
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(pos), button(true)], false);
    frame(vec![button(false)], false);
    assert!(app.layout.panel_active(panel));
    assert!(!app.help.is_open());
    Ok(())
}
