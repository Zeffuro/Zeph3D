use std::fs;

use super::{Document, EditorApp, Panel, Result, WindowOperation, egui, recents};
use crate::editor::ui_authoring::WidgetSelection;
use eframe::App;
use zeph_asset::AssetId;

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
        "Output folder",
        "Checked",
        "Validate dependencies",
        "Player and runtime options",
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
