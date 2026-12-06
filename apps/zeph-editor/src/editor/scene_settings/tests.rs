use std::{fs, path::Path};

use eframe::egui::{self, Event, Pos2, RawInput, Rect, Shape, vec2};
use zeph_render::{
    RuntimeUiMode,
    editing::{EditCommand, EditSession},
};

use super::Editor;
use crate::editor::{Document, scene_entities};

#[test]
fn scene_settings_property_rows_align_controls_at_both_widths() {
    use crate::editor::workbench_inspector::property_row;

    for (width, wide) in [(200.0, false), (480.0, true)] {
        let context = egui::Context::default();
        let mut controls = [Rect::NOTHING; 2];
        let output = context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 300.0))),
                ..Default::default()
            },
            |ui| {
                controls[0] = property_row(ui, "Obstruction response", |ui, label| {
                    egui::ComboBox::from_id_salt(label)
                        .selected_text("Raise when close")
                        .show_ui(ui, |_| {})
                        .response
                        .labelled_by(label)
                        .rect
                });
                let mut distance = 4.5;
                controls[1] = property_row(ui, "Distance", |ui, label| {
                    ui.add(egui::DragValue::new(&mut distance))
                        .labelled_by(label)
                        .rect
                });
            },
        );
        assert_eq!(controls[0].left(), controls[1].left());
        let title = position(&output, "Obstruction response").expect("property label");
        if wide {
            assert!(title.x < controls[0].left());
            assert!(title.y < controls[0].bottom());
        } else {
            assert!(title.y < controls[0].top());
        }
    }
}

#[test]
fn scene_settings_search_filters_effects_and_keeps_entity_selection() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scene_id = "local-shadow-workshop";
    let mut editor = Editor::from_session(EditSession::load(&root)?, &root, None);
    editor.select(scene_id.to_owned());
    let scene = scene_entities(&editor.session, scene_id).expect("entity scene");
    assert!(
        editor
            .entities
            .select_entity(scene_id, scene, Some("block"), false)
    );
    let initial_revision = editor.session.revision();

    for width in [285.0, 600.0] {
        let context = egui::Context::default();
        let mut draw = |events| {
            context.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1200.0))),
                    events,
                    ..Default::default()
                },
                |ui| editor.scene_settings_panel(ui),
            )
        };
        let initial = draw(Vec::new());
        assert!(position(&initial, "Scene title").is_some());
        assert!(position(&initial, "Environment and background").is_some());
        let search = position(&initial, "Search scene settings").expect("search field");
        let click = |pressed| Event::PointerButton {
            pos: search,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(vec![Event::PointerMoved(search), click(true), click(false)]);
        let bloom = draw(vec![Event::Text("BLOOM threshold".to_owned())]);
        assert!(position(&bloom, "Bloom").is_some());
        assert!(position(&bloom, "Fog").is_none());
        assert!(position(&bloom, "Scene title").is_none());
        let search = draw(vec![Event::Text(" unknown".to_owned())]);
        assert!(position(&search, "No matching scene settings").is_some());
    }

    assert_eq!(editor.entities.selected(), Some("block"));
    assert_eq!(editor.session.revision(), initial_revision);
    Ok(())
}

#[test]
fn scene_settings_gameplay_reveal_and_add_use_the_edit_history() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scene_id = "local-shadow-workshop";
    let mut editor = Editor::from_session(EditSession::load(&root)?, &root, None);
    editor.select(scene_id.to_owned());
    let initial_revision = editor.session.revision();
    let context = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(285.0, 900.0))),
                events,
                ..Default::default()
            },
            |ui| editor.scene_settings_contents(ui),
        )
    };
    let click = |point| {
        let button = |pressed| Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![Event::PointerMoved(point), button(true), button(false)]
    };

    editor.focus_gameplay_variables(&context);
    let output = draw(&mut editor, Vec::new());
    assert!(position(&output, "Gameplay variables").is_some());
    assert!(position(&output, "Environment and background").is_none());
    let name = position(&output, "New variable").expect("new variable field");
    draw(&mut editor, click(name));
    draw(&mut editor, vec![Event::Text("ammo_count".into())]);
    assert_eq!(editor.session.revision(), initial_revision);

    let updated = draw(&mut editor, Vec::new());
    let add = position(&updated, "Add variable").expect("add button");
    draw(&mut editor, click(add));
    let variables = &scene_entities(&editor.session, scene_id)
        .expect("entity scene")
        .gameplay_values;
    assert_eq!(
        variables.get("ammo_count"),
        Some(&zeph_render::GameplayValue::Integer(0))
    );
    assert_eq!(editor.session.revision(), initial_revision + 1);
    editor.execute(zeph_render::editing::EditCommand::Undo {});
    assert!(
        !scene_entities(&editor.session, scene_id)
            .expect("entity scene")
            .gameplay_values
            .contains_key("ammo_count")
    );
    Ok(())
}

#[test]
fn runtime_ui_settings_controls_inherit_attach_and_disable() -> anyhow::Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let manifest = root.join("project.json");
    fs::create_dir_all(root.join("assets/ui"))?;
    fs::create_dir_all(root.join("assets/texture"))?;
    fs::write(
        root.join("assets/texture/shaped-ui-font.zasset"),
        include_bytes!("../../../../../projects/showcase/assets/texture/shaped-ui-font.zasset"),
    )?;
    fs::write(
        root.join("assets/ui/hud.json"),
        br#"{"schema_version":3,"nodes":[{"id":1,"kind":{"type":"label"},"text":"HUD"}]}"#,
    )?;
    fs::write(
        &manifest,
        br#"{"version":1,"title":"UI settings","default_scene":"level","scenes":[
        {"id":"hud","title":"HUD source","background":[0,0,0],"geometry":{"type":"entities","entities":[]},
         "runtime_ui":{"document":"ui/hud","font":"texture/shaped-ui-font","shaped_font":true}},
        {"id":"level","title":"Level","background":[0,0,0],"geometry":{"type":"entities","entities":[]}}
        ]}"#,
    )?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Editor::from_session(session, root, None);
    editor.document = Some(document);
    let context = egui::Context::default();
    let draw = |editor: &mut Editor, show: fn(&mut Editor, &mut egui::Ui), events| {
        context.run_ui(
            RawInput {
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 900.0))),
                events,
                ..Default::default()
            },
            |ui| show(editor, ui),
        )
    };
    let click = |editor: &mut Editor, show, label| {
        let output = draw(editor, show, Vec::new());
        let pos = position(&output, label).unwrap_or_else(|| panic!("Cannot locate {label}"));
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(editor, show, vec![Event::PointerMoved(pos), button(true)]);
        draw(editor, show, vec![button(false)]);
    };

    click(&mut editor, Editor::project_settings_panel, "None");
    click(
        &mut editor,
        Editor::project_settings_panel,
        "HUD source (ui/hud)",
    );
    assert_eq!(editor.inspect_ui_authoring()?["document_id"], "ui/hud");
    assert!(editor.runtime_ui_preview().is_none());
    editor.open_ui_authoring()?;
    let output = draw(&mut editor, Editor::ui_authoring_inspector, Vec::new());
    assert!(position(&output, "Project Default UI (ui/hud)").is_some());
    assert!(position(&output, "Use scene attachment").is_some());

    click(
        &mut editor,
        Editor::ui_authoring_inspector,
        "Attach another UI document…",
    );
    click(&mut editor, Editor::ui_authoring_inspector, "Use existing");
    let show_hierarchy = |editor: &mut Editor, ui: &mut egui::Ui| {
        let _ = editor.hierarchy(ui);
    };
    click(&mut editor, show_hierarchy, "...");
    click(&mut editor, show_hierarchy, "Edit in context");
    let output = draw(&mut editor, Editor::ui_authoring_inspector, Vec::new());
    assert!(position(&output, "This scene").is_some());
    assert!(position(&output, "Attach UI").is_none());
    click(
        &mut editor,
        Editor::ui_authoring_inspector,
        "Attach another UI document…",
    );
    let output = draw(&mut editor, Editor::ui_authoring_inspector, Vec::new());
    assert!(position(&output, "Choose a scene").is_some());
    click(&mut editor, Editor::ui_authoring_inspector, "Blank");
    click(
        &mut editor,
        Editor::ui_authoring_inspector,
        "Create & Attach",
    );
    assert_eq!(editor.inspect_ui_authoring()?["document_id"], "ui/level-ui");
    click(
        &mut editor,
        Editor::scene_settings_contents,
        "Use scene attachment",
    );
    click(&mut editor, Editor::scene_settings_contents, "No UI");
    let scene = editor.session.inspect_scene("level")?.scene;
    assert_eq!(scene.runtime_ui_mode(), RuntimeUiMode::Disabled);
    assert!(scene.has_runtime_ui_override());
    assert!(editor.runtime_ui_preview().is_none());
    assert!(editor.ui_design_active());

    editor.execute(EditCommand::Undo {});
    assert_eq!(editor.inspect_ui_authoring()?["document_id"], "ui/level-ui");
    assert!(editor.runtime_ui_preview().is_some());
    Ok(())
}

fn position(output: &egui::FullOutput, label: &str) -> Option<Pos2> {
    fn find(shape: &Shape, label: &str) -> Option<Pos2> {
        match shape {
            Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .find_map(|clipped| find(&clipped.shape, label))
}
