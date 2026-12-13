use std::path::Path;

use eframe::egui::{Key, Modifiers};
use zeph_render::editing::EditSession;

use super::*;
use crate::editor::profiler::link_rect;

const FIXTURE: &[u8] = br#"{
    "version":1,"title":"Console","default_scene":"first",
    "scenes":[
        {"id":"first","title":"First","background":[0,0,0],"geometry":{"type":"entities","entities":[]}},
        {"id":"other","title":"Other","background":[0,0,0],"geometry":{"type":"entities","entities":[
            {"id":"a","name":"First Beacon"},{"id":"b","name":"Second Beacon"}
        ]}}
    ]
}"#;

#[test]
fn console_command_recall_restores_the_draft_and_bounds_history() {
    let mut prompt = Prompt {
        input: "  help  ".into(),
        ..Prompt::default()
    };
    assert_eq!(prompt.submit().as_deref(), Some("help"));
    for index in 0..HISTORY {
        prompt.input = format!("scenes {index}");
        assert!(prompt.submit().is_some());
    }
    assert_eq!(prompt.history.len(), HISTORY);
    assert_eq!(prompt.history.front().map(String::as_str), Some("scenes 0"));
    prompt.input = "sel".into();
    assert!(prompt.recall(true));
    assert_eq!(prompt.input, format!("scenes {}", HISTORY - 1));
    assert!(prompt.recall(false));
    assert_eq!(prompt.input, "sel");
    assert!(!prompt.recall(false));
}

#[test]
fn narrow_console_keeps_command_entry_and_run_available() -> Result<()> {
    let session = EditSession::read_manifest(FIXTURE)?;
    let mut editor = Editor::from_session(session, Path::new("."), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let draw = |editor: &mut Editor, width, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(920.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let dock =
                    egui::Rect::from_min_size(egui::pos2(10.0, 320.0), egui::vec2(width, 50.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(dock), |ui| {
                    ui.shrink_clip_rect(dock);
                    editor.show_interactive_console(ui, true);
                });
            },
        )
    };
    let button = |frame: &egui::FullOutput, name| {
        let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(name))
            .unwrap_or_else(|| panic!("Missing {name}"));
        let rect = node.bounds().unwrap();
        egui::Rect::from_min_max(
            egui::pos2(rect.x0 as f32, rect.y0 as f32),
            egui::pos2(rect.x1 as f32, rect.y1 as f32),
        )
    };
    for width in [77.0, 95.0, 120.0, 160.0] {
        let frame = draw(&mut editor, width, vec![]);
        let entry = button(&frame, "Console command");
        assert!(
            entry.width() >= 35.0 && entry.right() <= 10.0 + width,
            "Console command at {width}: {entry:?}"
        );
    }
    let click = |editor: &mut Editor, label| {
        let pos = button(&draw(editor, 77.0, vec![]), label).center();
        for pressed in [true, false] {
            draw(
                editor,
                77.0,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
    };
    click(&mut editor, "Console command");
    draw(&mut editor, 77.0, vec![egui::Event::Text("help".into())]);
    click(&mut editor, "Console actions");
    let menu = draw(&mut editor, 77.0, vec![]);
    assert!(link_rect(&menu, MSAA_WARNING).is_some());
    click(&mut editor, "Run");
    assert_eq!(
        editor.profiler.console.command.history.back().unwrap(),
        "help"
    );
    assert!(
        editor
            .profiler
            .logs
            .back()
            .unwrap()
            .message
            .contains("Clear messages")
    );
    Ok(())
}

#[test]
fn compact_console_keeps_the_last_message_and_prompt_readable() -> Result<()> {
    let session = EditSession::read_manifest(FIXTURE)?;
    let mut editor = Editor::from_session(session, Path::new("."), None);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    editor.profiler.note_status("Last message", None);
    let draw = |editor: &mut Editor, width, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(920.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let dock =
                    egui::Rect::from_min_size(egui::pos2(10.0, 320.0), egui::vec2(width, 58.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(dock), |ui| {
                    ui.shrink_clip_rect(dock);
                    editor.show_interactive_console(ui, width == 280.0);
                });
            },
        )
    };
    for width in [450.0, 280.0, 850.0] {
        draw(&mut editor, width, vec![]);
        let frame = draw(&mut editor, width, vec![]);
        let prompt = link_rect(&frame, "Type help for commands").unwrap();
        let message = link_rect(&frame, "Last message").expect("visible log row");
        let clip = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Last message" => Some(s.clip_rect),
                _ => None,
            })
            .unwrap();
        assert!(
            clip.contains_rect(message) && message.bottom() < prompt.top(),
            "width {width}, log {message:?}, clip {clip:?}, prompt {prompt:?}"
        );
        let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.label() == Some("Console command"))
        );
    }
    let click = |editor: &mut Editor, label| {
        let pos = link_rect(&draw(editor, 450.0, vec![]), label)
            .unwrap_or_else(|| panic!("Missing {label}"))
            .center();
        let mouse = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        draw(
            editor,
            450.0,
            vec![egui::Event::PointerMoved(pos), mouse(true)],
        );
        draw(editor, 450.0, vec![mouse(false)])
    };
    click(&mut editor, "Filters");
    click(&mut editor, "Search messages");
    draw(
        &mut editor,
        450.0,
        vec![egui::Event::Text("unmatched".into())],
    );
    assert!(editor.profiler.console.visible.is_empty());
    editor.profiler.console.query.clear();
    click(&mut editor, "Errors");
    let frame = draw(&mut editor, 450.0, vec![]);
    assert!(link_rect(&frame, "Filtered").is_some());
    assert!(link_rect(&frame, "No matching messages").is_some());
    click(&mut editor, "All");
    let copied = click(&mut editor, "Copy");
    assert!(copied.platform_output.commands.iter().any(|command| {
        matches!(command, egui::OutputCommand::CopyText(text) if text.ends_with("Last message\n"))
    }));
    assert_eq!(editor.profiler.console.visible.len(), 1);
    click(&mut editor, "Clear");
    assert!(editor.profiler.logs.is_empty());
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn console_command_input_runs_existing_editor_actions() -> Result<()> {
    let session = EditSession::read_manifest(FIXTURE)?;
    let mut editor = Editor::from_session(session, Path::new("."), None);
    let ctx = egui::Context::default();
    fn draw(
        ctx: &egui::Context,
        editor: &mut Editor,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(870.0, 250.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.show_interactive_console(ui, false);
            },
        )
    }
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    draw(&ctx, &mut editor, vec![]);
    let output = draw(&ctx, &mut editor, vec![]);
    let position = link_rect(&output, "Type help for commands")
        .expect("visible Console prompt")
        .center();
    let mouse = |pressed| egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    draw(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(position), mouse(true)],
    );
    draw(&ctx, &mut editor, vec![mouse(false)]);
    for command in [
        "scene other",
        "entities second",
        "select b",
        "deselect",
        "select missing",
    ] {
        draw(&ctx, &mut editor, vec![egui::Event::Text(command.into())]);
        draw(&ctx, &mut editor, vec![key(Key::Enter)]);
        draw(&ctx, &mut editor, vec![]);
        if command == "select b" {
            assert_eq!(editor.entities.selected(), Some("b"));
        }
    }
    assert_eq!(editor.selected, "other");
    assert!(editor.entities.selected().is_none());
    assert!(
        editor
            .profiler
            .logs
            .iter()
            .any(|log| { log.message.contains("Second Beacon") && log.links.len() == 1 })
    );
    assert!(editor.profiler.logs.iter().any(|log| {
        log.level == LogLevel::Error && log.message.contains("unavailable in the active scene")
    }));
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn console_command_edits_use_shared_history_validation_and_extensions() -> Result<()> {
    let session = EditSession::read_manifest(FIXTURE)?;
    let mut editor = Editor::from_session(session, Path::new("."), None);
    let ctx = egui::Context::default();
    let run = |editor: &mut Editor, command| editor.run_console_command(&ctx, command);
    run(&mut editor, "scene other")?;
    run(&mut editor, "select b")?;
    let before = editor.session.manifest_json()?;
    for command in [
        "move 2 -1 4",
        "rotate y 45",
        "scale 2",
        "set name New beacon",
    ] {
        run(&mut editor, command)?;
    }
    let selected = &scene_entities(&editor.session, "other").unwrap().entities[1];
    assert_eq!(selected.name, "New beacon");
    assert_eq!(selected.transform.translation, [2.0, -1.0, 4.0]);
    assert!((selected.transform.rotation_degrees[1] - 45.0).abs() < 1e-4);
    assert_eq!(selected.transform.scale, [2.0; 3]);
    let after = editor.session.manifest_json()?;
    for command in [
        "move 1 2",
        "scale nan",
        "rotate fourth 10",
        "set translation.x infinity",
    ] {
        assert!(run(&mut editor, command).is_err(), "{command}");
        assert_eq!(editor.session.manifest_json()?, after);
    }
    for _ in 0..4 {
        run(&mut editor, "undo")?;
    }
    assert_eq!(editor.session.manifest_json()?, before);
    for command in ["move @a 1 2 3", "rotate @a y 90", "scale @a 1 2 1"] {
        run(&mut editor, command)?;
        assert_eq!(editor.entities.selected(), Some("b"));
    }
    let scene = scene_entities(&editor.session, "other").unwrap();
    assert_eq!(scene.entities[0].transform.translation, [1.0, 2.0, 3.0]);
    assert_eq!(scene.entities[0].transform.scale, [1.0, 2.0, 1.0]);
    assert_eq!(
        scene.entities[1].transform,
        zeph_render::EntityTransform::default()
    );
    assert!(run(&mut editor, "move @absent 1 0 0").is_err());
    assert_eq!(editor.entities.selected(), Some("b"));
    for _ in 0..3 {
        run(&mut editor, "undo")?;
    }
    assert_eq!(editor.session.manifest_json()?, before);
    run(
        &mut editor,
        r#"edit set_entity_property {"scene":"other","entities":["b"],"property":{"field":"component_presence","component":"zeph/visual-offset","present":true}}"#,
    )?;
    run(&mut editor, "set zeph/visual-offset.x 3")?;
    let component = scene_entities(&editor.session, "other").unwrap().entities[1]
        .components
        .get("zeph/visual-offset")
        .unwrap();
    assert_eq!(component.fields()["x"], 3.0);
    run(&mut editor, "showcase-tools/insert-marker")?;
    assert!(
        scene_entities(&editor.session, "other")
            .unwrap()
            .entities
            .iter()
            .any(|entity| entity.id == "showcase-marker-1")
    );
    run(&mut editor, "help")?;
    assert!(!editor.profiler.logs.is_empty());
    run(&mut editor, "cls")?;
    assert!(editor.profiler.logs.is_empty());
    Ok(())
}

#[test]
fn console_command_suggestions_resolve_names_to_ids_and_include_extensions() -> Result<()> {
    let session = EditSession::read_manifest(FIXTURE)?;
    let mut editor = Editor::from_session(session, Path::new("."), None);
    let ctx = egui::Context::default();
    assert!(editor.console_suggestions("cl").contains(&"cls".into()));
    assert_eq!(editor.console_suggestions("scene oth"), ["scene other"]);
    editor.run_console_command(&ctx, "scene other")?;
    assert_eq!(editor.console_suggestions("select second"), ["select b"]);
    assert_eq!(editor.console_suggestions("move @second"), ["move @b"]);
    assert!(editor.console_suggestions("move @b 1").is_empty());
    assert_eq!(
        editor.console_suggestions("showcase-tools/ins"),
        ["showcase-tools/insert-marker"]
    );
    assert_eq!(
        editor.console_suggestions("set translation.y"),
        ["set translation.y "]
    );
    assert!(
        editor
            .console_suggestions(r#"edit set_entity_property {"#)
            .is_empty()
    );
    Ok(())
}
