use std::fs;

use super::{Document, EditorApp, Panel, Result, WindowOperation, egui, recents};
use crate::editor::ui_authoring::WidgetSelection;
use eframe::App;
use zeph_asset::AssetId;

#[test]
fn compact_play_preview_keeps_scene_context_and_restores_the_docks() -> Result<()> {
    use crate::editor::play::{Command, Mode};

    let fixture = tempfile::tempdir()?;
    let manifest = fixture.path().join("project.json");
    fs::write(
        &manifest,
        br#"{"version":1,"title":"Lantern Crossing","default_scene":"courtyard","scenes":[
        {"id":"courtyard","title":"Lantern Courtyard","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}]}"#,
    )?;
    let (document, session) = Document::load(&manifest)?;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = EditorApp::new(
        &ctx,
        None,
        document,
        session,
        fixture.path(),
        recents::RecentProjects::load(None),
    );
    let draw = |app: &mut EditorApp, size, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                focused: true,
                events,
                ..Default::default()
            },
            |ui| {
                app.workbench_toolbar(ui);
            },
        )
    };
    let short = egui::vec2(470.0, 380.0);
    let shows = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label
                && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
        })
    };
    let focus_button = |output: egui::FullOutput, label: &str| {
        output
            .platform_output
            .accesskit_update
            .expect("Workbench accessibility tree")
            .nodes
            .iter()
            .find_map(|(_, node)| {
                if node.role() == egui::accesskit::Role::Button && node.label() == Some(label) {
                    node.bounds()
                } else {
                    None
                }
            })
            .map(|bounds| {
                egui::pos2(
                    ((bounds.x0 + bounds.x1) / 2.0) as f32,
                    ((bounds.y0 + bounds.y1) / 2.0) as f32,
                )
            })
            .unwrap_or_else(|| panic!("Missing {label} button"))
    };
    let click = |app: &mut EditorApp, pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            app,
            short,
            vec![egui::Event::PointerMoved(pos), button(true)],
        );
        draw(app, short, vec![button(false)]);
    };
    let has_scene_tab = |app: &mut EditorApp, height| {
        // This fixture paints the workbench without a GPU preview.
        app.editor.preview_pending = false;
        let pane = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(264.0, height));
        let viewport = egui::Context::default().run_ui(
            egui::RawInput {
                screen_rect: Some(pane),
                ..Default::default()
            },
            |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                    ui.set_clip_rect(pane);
                    assert!((ui.available_height() - height).abs() < 1.0);
                    super::show_viewport(ui, &mut app.editor);
                });
            },
        );
        shows(&viewport, "+")
    };

    assert!(has_scene_tab(&mut app, 155.0));
    let tabs = app.editor.open_scene_tabs().to_vec();
    app.editor.change_play(Command::Start)?;
    app.editor.change_play(Command::Pause)?;
    assert!(has_scene_tab(&mut app, 240.0));
    assert!(
        !has_scene_tab(&mut app, 155.0),
        "Inactive scene tabs take space from short Play previews"
    );
    let playing = draw(&mut app, short, Vec::new());
    for label in ["Editing: Lantern Courtyard", "Playing: Lantern Courtyard"] {
        assert!(shows(&playing, label), "Missing {label} in compact Play");
    }
    let dock_layout = app.layout.snapshot()?;
    click(&mut app, focus_button(playing, "Focus viewport"));
    assert!(app.viewport_focused);
    assert!(app.editor.play.mode() == Mode::Paused);
    assert!(!app.editor.game_input_captured(&ctx));
    let focused = draw(&mut app, short, Vec::new());
    assert!(shows(&focused, "Editing: Lantern Courtyard"));
    assert!(shows(&focused, "Playing: Lantern Courtyard"));
    click(&mut app, focus_button(focused, "Restore dock layout"));
    assert!(!app.viewport_focused);
    assert_eq!(app.layout.snapshot()?, dock_layout);
    app.editor.change_play(Command::Stop)?;
    assert!(has_scene_tab(&mut app, 155.0));
    assert_eq!(app.editor.open_scene_tabs(), tabs);
    assert!(!app.editor.session.is_dirty());
    assert!(!app.editor.session.can_undo());
    Ok(())
}

#[test]
fn first_sprite_without_textures_opens_the_assets_dock_without_an_edit() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let manifest = fixture.path().join("project.json");
    fs::write(
        &manifest,
        br#"{"version":1,"title":"First Sprite","default_scene":"main","scenes":[
        {"id":"main","title":"Main","background":[0,0,0],"projection":"orthographic",
        "geometry":{"type":"entities","entities":[]}}]}"#,
    )?;
    let (document, session) = Document::load(&manifest)?;
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &ctx,
        None,
        document,
        session,
        fixture.path(),
        recents::RecentProjects::load(None),
    );
    app.set_panel_visible(Panel::Assets, false)?;
    let draw = |app: &mut EditorApp, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100.0, 750.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
        )
    };
    let point = |output: &egui::FullOutput, label: &str| {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
    };
    let click = |app: &mut EditorApp, pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        draw(app, vec![egui::Event::PointerMoved(pos), button(true)]);
        draw(app, vec![button(false)])
    };
    draw(&mut app, vec![]);
    let output = draw(&mut app, vec![]);
    click(
        &mut app,
        point(&output, "Add root").expect("Hierarchy toolbar"),
    );
    let output = draw(&mut app, vec![egui::Event::Text("Sprite".into())]);
    click(&mut app, point(&output, "Sprite").expect("Sprite command"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let output = loop {
        let output = draw(&mut app, vec![]);
        if !app.editor.assets.is_busy() {
            break output;
        }
        assert!(std::time::Instant::now() < deadline, "Initial asset scan");
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(point(&output, "Import an image to create a Sprite.").is_some());
    click(
        &mut app,
        point(&output, "Open Assets").expect("Texture import route"),
    );
    let output = draw(&mut app, vec![]);
    assert!(app.layout.panel_active(Panel::Assets));
    assert!(point(&output, "Texture").is_some());
    assert!(point(&output, "Drop files here to import assets").is_some());
    assert!(!app.editor.session.is_dirty());
    assert!(!app.editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_design_uses_the_workbench_inspector() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let manifest = fixture.path().join("project.json");
    let assets = fixture.path().join("assets");
    fs::create_dir_all(assets.join("ui"))?;
    fs::create_dir_all(assets.join("texture"))?;
    fs::write(
        assets.join("texture/shaped-ui-font.zasset"),
        include_bytes!("../../../../../projects/showcase/assets/texture/shaped-ui-font.zasset"),
    )?;
    fs::write(
        assets.join("ui/layout.json"),
        br#"{"schema_version":3,"nodes":[{"id":1,"kind":{"type":"label"},"text":"Signal marks"}]}"#,
    )?;
    fs::write(
        &manifest,
        br#"{"version":1,"title":"UI Design","default_scene":"main","scenes":[
        {"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"marker","name":"Marker"}]},
        "runtime_ui":{"document":"ui/layout","font":"texture/shaped-ui-font","shaped_font":true}}]}"#,
    )?;
    let (document, session) = Document::load(&manifest)?;
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &ctx,
        None,
        document,
        session,
        fixture.path(),
        recents::RecentProjects::load(None),
    );
    app.activate_panel(Panel::RuntimeUi)?;
    app.layout.save_if_changed()?;
    let (layout, error) = super::Layout::load(fixture.path());
    assert!(error.is_none());
    assert!(layout.panel_active(Panel::Inspector));
    assert!(!layout.panel_visible(Panel::RuntimeUi));
    assert_eq!(app.editor.entities.selected(), Some("marker"));
    app.open_runtime_ui_tool(None)?;
    assert!(app.layout.panel_active(Panel::Hierarchy));
    assert!(app.layout.panel_active(Panel::Inspector));
    assert!(!app.layout.panel_visible(Panel::RuntimeUi));
    assert!(app.editor.ui_inspector_active());
    app.editor.select_ui_widget(Some(WidgetSelection {
        document: AssetId::parse("ui/layout")?,
        widget: 1,
    }))?;

    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.ui(ui, &mut eframe::Frame::_new_kittest());
    });
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Text")
    }));
    app.editor.select_ui_widget(None)?;
    app.open_help(&ctx);
    let mut help = |events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 620.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.show_help(ui.ctx()),
        )
    };
    help(vec![]);
    help(vec![egui::Event::Text("set_hud_gameplay_label".into())]);
    help(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert_eq!(
        app.editor
            .selected_ui_widget()
            .map(|selection| selection.widget),
        Some(1)
    );
    assert!(!app.editor.session.is_dirty());
    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.ui(ui, &mut eframe::Frame::_new_kittest());
    });
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Gameplay text")
    }));
    Ok(())
}

#[test]
fn ui_design_shows_the_attach_form_from_an_entity_selection() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let manifest = fixture.path().join("project.json");
    fs::write(
        &manifest,
        br#"{"version":1,"title":"Title","default_scene":"main","scenes":[
        {"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"marker","name":"Marker"}]}}]}"#,
    )?;
    let (document, session) = Document::load(&manifest)?;
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &ctx,
        None,
        document,
        session,
        fixture.path(),
        recents::RecentProjects::load(None),
    );
    assert_eq!(app.editor.entities.selected(), Some("marker"));

    app.editor.session.begin_transaction()?;
    assert!(app.open_runtime_ui_tool(None).is_err());
    assert_eq!(app.editor.entities.selected(), Some("marker"));
    assert!(!app.editor.ui_design_active());
    app.editor.session.cancel_transaction()?;

    app.open_runtime_ui_tool(None)?;
    assert!(app.editor.ui_inspector_active());
    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.ui(ui, &mut eframe::Frame::_new_kittest());
    });
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Title Screen")
    }));
    assert!(!app.editor.session.is_dirty());
    Ok(())
}

#[test]
fn project_export_opens_in_a_window_and_can_dock_again() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let manifest = fixture.path().join("project.json");
    fs::write(
        &manifest,
        br#"{"version":1,"title":"Export","default_scene":"main","scenes":[
        {"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}]}"#,
    )?;
    let (document, session) = Document::load(&manifest)?;
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &ctx,
        None,
        document,
        session,
        fixture.path(),
        recents::RecentProjects::load(None),
    );
    assert!(!app.layout.panel_visible(Panel::Export));
    app.open_tool(Panel::Export)?;
    assert!(app.tool_windows.contains(Panel::Export));
    assert!(!app.layout.panel_visible(Panel::Export));
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 900.0),
        )),
        ..Default::default()
    };
    let mut draw = || {
        ctx.run_ui(input(), |ui| {
            app.show_tool_windows(ui.ctx());
        })
    };
    draw();
    let output = draw();
    let mut labels = vec![
        "Dock in workbench",
        "Profile",
        "Targets",
        "Output",
        "Readiness",
        "Output folder",
        "Checked",
        "Current host options",
    ];
    if cfg!(windows) {
        labels.push("Choose parent folder…");
    }
    for label in labels {
        assert!(
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
            }),
            "Export window is missing {label}"
        );
    }
    app.tool_window(Panel::Export, WindowOperation::Dock)?;
    assert!(!app.tool_windows.contains(Panel::Export));
    assert!(app.layout.panel_active(Panel::Export));
    app.open_tool(Panel::Export)?;
    assert!(app.tool_windows.contains(Panel::Export));
    assert!(!app.layout.panel_visible(Panel::Export));
    Ok(())
}
