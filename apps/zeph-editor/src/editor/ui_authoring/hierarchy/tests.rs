use std::{fs, path::Path};

use anyhow::Result;
use serde_json::{Value, json};
use zeph_render::{
    RuntimeUiMode,
    editing::{EditCommand, EditSession},
};

use crate::editor::{
    Document as ProjectDocument, Editor, ui_authoring::document_settings::DocumentSection,
};

use super::*;

mod canvas_reveal;
mod canvas_toolbar;
mod compact_actions;
mod compact_widget_rows;
mod component_search;
mod scene_identity;
mod scene_return;

#[test]
fn widget_search_buffer_preserves_unicode_and_decimal_substrings() {
    let mut search = document::SearchBuffer::default();
    for (value, filter) in [
        ("Pause Settings", "se sett"),
        ("Pause Settings", "settings!"),
        ("SÉLECTION", "élec"),
        ("ΟΣ", "ος"),
        ("ΟΣ", "οσ"),
        ("İ", "i\u{307}"),
        ("Label", "é"),
        ("", ""),
    ] {
        assert_eq!(
            search.contains(value, filter),
            value.to_lowercase().contains(filter),
            "{value:?}, {filter:?}"
        );
    }
    for id in [0_u32, 1, 120_030, u32::MAX] {
        for filter in [
            "",
            "00",
            "30",
            "1200",
            "0120",
            "4294967295",
            "٠",
            "-1",
            "99",
        ] {
            assert_eq!(
                search.contains_id(id, filter),
                id.to_string().contains(filter),
                "{id}, {filter:?}"
            );
        }
    }
}

fn text_center(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    text_position(output, label).unwrap_or_else(|| panic!("Cannot locate {label}"))
}

fn text_position(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .rev()
        .find_map(|shape| find(&shape.shape, label).filter(|pos| shape.clip_rect.contains(*pos)))
}

fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
    button(pos, egui::PointerButton::Primary, pressed)
}

fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn shared_ui_editor(root: &Path, garden_title: &str, courtyard_title: &str) -> Result<Editor> {
    let manifest = root.join("project.json");
    let font = "assets/texture/shaped-ui-font.zasset";
    fs::create_dir_all(root.join("assets/texture"))?;
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase")
            .join(font),
        root.join(font),
    )?;
    let scene = |id, title| {
        json!({
            "id": id, "title": title, "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": [{"id": "scenery", "name": "Scenery"}]},
            "runtime_ui": {"document": "ui/shared", "font": "texture/shaped-ui-font", "shaped_font": true}
        })
    };
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version": 1, "title": "Lantern Trail", "default_scene": "garden",
            "scenes": [scene("garden", garden_title), scene("courtyard", courtyard_title)],
            "runtime_ui_overrides": {
                "ui/shared": {"schema_version": 3, "startup_layer": "hud", "nodes": [
                    {"id": 1, "layer": "hud", "kind": {"type":"label"}, "text": "Find the lantern"},
                    {"id": 2, "layer": "pause", "kind": {"type":"label"}, "text": "Continue the trail"}
                ]}
            }
        }))?,
    )?;
    let (document, session) = ProjectDocument::load(&manifest)?;
    let mut editor = Editor::from_session(session, root, None);
    editor.document = Some(document);
    Ok(editor)
}

#[test]
fn runtime_ui_hierarchy_opens_shared_pause_from_each_scene_and_preserves_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    let ctx = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        ctx.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(425.0, 545.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.hierarchy(ui);
            },
        )
    };
    let click = |editor: &mut Editor, label| {
        let output = draw(editor, Vec::new());
        let pos = text_center(&output, label);
        draw(
            editor,
            vec![egui::Event::PointerMoved(pos), primary(pos, true)],
        );
        draw(editor, vec![primary(pos, false)]);
    };
    let toolbar = egui::Context::default();
    let draw_toolbar = |editor: &mut Editor, events| {
        toolbar.run_ui(
            egui::RawInput {
                focused: true,
                events,
                ..Default::default()
            },
            |ui| {
                ui.horizontal_wrapped(|ui| editor.ui_canvas_toolbar(ui));
            },
        )
    };
    let click_toolbar = |editor: &mut Editor, label: &str| {
        let pos = text_center(&draw_toolbar(editor, Vec::new()), label);
        draw_toolbar(
            editor,
            vec![egui::Event::PointerMoved(pos), primary(pos, true)],
        );
        draw_toolbar(editor, vec![primary(pos, false)]);
    };
    let check_breadcrumb = |editor: &mut Editor, scene_title: &str| {
        let selected = editor.selected.clone();
        let history = (
            editor.session.revision(),
            editor.session.can_undo(),
            editor.session.can_redo(),
        );
        let output = draw_toolbar(editor, Vec::new());
        let scene = text_center(&output, scene_title);
        let document = text_center(&output, "Shared UI");
        let page = text_center(&output, "Pause");
        assert!(scene.x < document.x && document.x < page.x);
        click_toolbar(editor, scene_title);
        assert!(matches!(
            editor.ui_authoring.reveal_document_section,
            Some(DocumentSection::Scene)
        ));
        click_toolbar(editor, "Shared UI");
        assert!(matches!(
            editor.ui_authoring.reveal_document_section,
            Some(DocumentSection::Document)
        ));
        assert_eq!(editor.selected, selected);
        assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
        assert_eq!(
            (
                editor.session.revision(),
                editor.session.can_undo(),
                editor.session.can_redo()
            ),
            history
        );
    };
    let press = |editor: &mut Editor, key| {
        for pressed in [true, false] {
            draw(
                editor,
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    };
    let initial = draw(&mut editor, Vec::new());
    let scenery = text_center(&initial, "Scenery");
    assert!(scenery.y < text_center(&initial, "UI Document").y);
    assert!(text_position(&initial, "Pause").is_none());
    click(&mut editor, "UI Document");
    let opened = draw(&mut editor, Vec::new());
    for label in [
        "UI Document",
        "Shared",
        "Used by 2 scenes",
        "HUD",
        "Pause",
        "Settings",
        "Confirmation",
    ] {
        assert!(text_position(&opened, label).is_some(), "Missing {label}");
    }
    let document = text_center(&opened, "UI Document");
    let page = text_center(&opened, "Pause");
    assert_eq!(text_center(&opened, "Scenery"), scenery);
    assert!(page.x > document.x - 12.0 && page.y > document.y);
    click(&mut editor, "Used by 2 scenes");
    let references = draw(&mut editor, Vec::new());
    assert!(text_position(&references, "Lantern Courtyard").is_some());
    press(&mut editor, egui::Key::ArrowDown);
    press(&mut editor, egui::Key::Enter);
    assert_eq!(editor.selected, "garden");
    press(&mut editor, egui::Key::ArrowDown);
    assert_eq!(editor.selected, "garden");
    press(&mut editor, egui::Key::Enter);
    assert_eq!(editor.selected, "courtyard");
    assert!(!editor.session.is_dirty());

    click(&mut editor, "Filter hierarchy");
    draw(&mut editor, vec![egui::Event::Text("pause".into())]);
    click(&mut editor, "Pause");
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    let filtered = draw(&mut editor, Vec::new());
    assert!(text_position(&filtered, "pause").is_some());
    assert!(text_position(&filtered, "Scenery").is_none());
    assert!(text_position(&filtered, "HUD").is_none());

    editor.set_ui_preview(Some(crate::preview::PreviewSettings {
        layer: Layer::Hud,
        ..editor.runtime_ui_preview().unwrap()
    }))?;
    draw(&mut editor, Vec::new());
    let revealed = draw(&mut editor, Vec::new());
    assert!(text_position(&revealed, "Scenery").is_some());
    assert!(text_position(&revealed, "pause").is_none());

    click(&mut editor, "Pause");
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    click(&mut editor, "Continue the trail");
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 2);
    press(&mut editor, egui::Key::ArrowLeft);
    assert!(editor.selected_ui_widget().is_none());
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    press(&mut editor, egui::Key::ArrowDown);
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 2);
    click(&mut editor, "Pause");
    assert!(editor.selected_ui_widget().is_none());
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    assert!(!editor.session.is_dirty());
    click(&mut editor, "Continue the trail");
    click(&mut editor, "...");
    click(&mut editor, "Edit in context");
    assert!(matches!(
        editor.ui_authoring.reveal_document_section,
        Some(DocumentSection::Scene)
    ));
    assert!(editor.selected_ui_widget().is_none());
    assert_eq!(editor.selected, "courtyard");
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    click(&mut editor, "...");
    click(&mut editor, "Open shared document");
    assert!(matches!(
        editor.ui_authoring.reveal_document_section,
        Some(DocumentSection::Document)
    ));
    assert_eq!(editor.selected, "courtyard");
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    assert!(!editor.session.is_dirty());
    check_breadcrumb(&mut editor, "Lantern Courtyard");
    click(&mut editor, "Continue the trail");
    let selected = editor.selected_ui_widget().unwrap().clone();
    assert_eq!(selected.widget, 2);
    editor.apply_ui_panel_edit(
        selected.document,
        RuntimeUiEdit::SetText {
            widget: 2,
            text: "Keep going".into(),
        },
    )?;
    editor.activate_scene_tab("garden".into())?;
    click(&mut editor, "Pause");
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    click(&mut editor, "Keep going");
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 2);
    check_breadcrumb(&mut editor, "Signal Garden");
    click(&mut editor, "Scenery");
    assert_eq!(editor.entities.selected(), Some("scenery"));
    click(&mut editor, "Filter hierarchy");
    draw(&mut editor, vec![egui::Event::Text("settings".into())]);
    for label in ["Pause", "Settings"] {
        click_toolbar(&mut editor, label);
    }
    assert_eq!(editor.hierarchy_ui_page(), Some(Layer::Settings));
    assert_eq!(editor.entities.selected(), None);
    assert!(editor.selected_ui_widget().is_none());
    draw(&mut editor, Vec::new());
    let filtered = draw(&mut editor, Vec::new());
    assert!(text_position(&filtered, "settings").is_some());
    assert!(text_position(&filtered, "Settings").is_some());
    assert!(text_position(&filtered, "Scenery").is_none());
    editor.set_ui_preview(Some(crate::preview::PreviewSettings {
        layer: Layer::Pause,
        ..editor.runtime_ui_preview().unwrap()
    }))?;
    draw(&mut editor, Vec::new());
    editor.save_project()?;

    editor.apply_edit(EditCommand::SetDefaultRuntimeUi {
        source_scene: Some("garden".into()),
    })?;
    editor.apply_edit(EditCommand::SetRuntimeUiStartupPage {
        scene: "courtyard".into(),
        page: Some(Layer::Pause),
    })?;
    editor.activate_scene_tab("courtyard".into())?;
    click(&mut editor, "...");
    click(&mut editor, "Revert override");
    assert_eq!(
        editor
            .session
            .inspect_scene("courtyard")?
            .scene
            .runtime_ui_mode(),
        RuntimeUiMode::Inherit
    );
    assert_eq!(editor.inspect_ui_authoring()?["startup_page"], "hud");
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(
        editor
            .session
            .inspect_scene("courtyard")?
            .scene
            .runtime_ui_mode(),
        RuntimeUiMode::Override
    );
    assert_eq!(editor.inspect_ui_authoring()?["startup_page"], "pause");
    drop(editor);

    let (_, reopened) = ProjectDocument::load(&root.path().join("project.json"))?;
    for scene in ["garden", "courtyard"] {
        let (_, document, ui) = attached_document(&reopened, scene).unwrap();
        assert_eq!(document.as_str(), "ui/shared");
        assert_eq!(
            ui.nodes.iter().find(|widget| widget.id == 2).unwrap().text,
            "Keep going"
        );
    }
    Ok(())
}

#[test]
fn runtime_ui_canvas_selection_replaces_the_hierarchy_document_anchor() -> Result<()> {
    #[derive(Debug, PartialEq, Eq)]
    enum Active {
        Document,
        Page(Layer),
        Widget(WidgetId),
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("runtime-ui".into())?;
    editor.set_ui_preview(Some(crate::preview::PreviewSettings {
        insets: [48.0; 4],
        ..Default::default()
    }))?;
    let revision = editor.session.revision();
    let context = egui::Context::default();
    let rect = egui::Rect::from_min_size(egui::pos2(20.0, 25.0), egui::vec2(480.0, 300.0));
    let frame = |editor: &mut Editor, events, select_document| {
        let mut active = None;
        let _ = context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(rect.expand(15.0)),
                events,
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    let response = ui.interact(
                        rect,
                        egui::Id::new("canvas selection"),
                        egui::Sense::click_and_drag(),
                    );
                    editor.interact_ui_canvas(ui, &response, rect).unwrap();
                    let mut widgets = for_authoring_scene(
                        &editor.session,
                        &editor.selected,
                        &[],
                        &editor.ui_authoring,
                        editor.hierarchy_ui_page(),
                        false,
                    )
                    .unwrap();
                    widgets.rebuild(ui, "");
                    active = widgets
                        .active_index()
                        .map(|index| match widgets.rows[index].kind {
                            RowKind::Document => Active::Document,
                            RowKind::Page(layer) => Active::Page(layer),
                            RowKind::Widget(node) => Active::Widget(node.id),
                            _ => panic!("Unexpected active row"),
                        });
                    if select_document {
                        let action = widgets
                            .select_document_row(ui, RowKind::Document, true)
                            .unwrap();
                        editor
                            .apply_widget_hierarchy_action(ui.ctx(), action)
                            .unwrap();
                    }
                });
            },
        );
        active
    };
    let click = |editor: &mut Editor, point| {
        frame(
            editor,
            vec![egui::Event::PointerMoved(point), primary(point, true)],
            false,
        );
        frame(editor, vec![primary(point, false)], false)
    };
    let blank_point = rect.min + egui::vec2(4.0, 4.0);
    let (page, widget_point) = {
        let (scene, id, document) = attached_document(&editor.session, &editor.selected).unwrap();
        let preview =
            editor
                .ui_authoring
                .preview(id, document, scene_startup_page(scene, document))?;
        let size = preview.settings.dimensions();
        let bounds = preview
            .items
            .iter()
            .find(|item| item.id == 5)
            .unwrap()
            .bounds;
        let widget = super::super::canvas::canvas_rect(rect, size, bounds).center();
        assert!(
            preview
                .widget_at(super::super::canvas::canvas_point(rect, blank_point, size))
                .is_none()
        );
        (preview.settings.layer, widget)
    };

    frame(&mut editor, Vec::new(), true);
    assert_eq!(
        frame(&mut editor, Vec::new(), false),
        Some(Active::Document)
    );
    assert_eq!(click(&mut editor, widget_point), Some(Active::Widget(5)));
    assert_eq!(
        editor
            .selected_ui_widget()
            .map(|selection| selection.widget),
        Some(5)
    );
    assert_eq!(click(&mut editor, blank_point), Some(Active::Page(page)));
    assert!(editor.selected_ui_widget().is_none());
    assert_eq!(editor.session.revision(), revision);
    Ok(())
}

#[test]
fn runtime_ui_hierarchy_add_ui_selects_only_the_new_widget() -> Result<()> {
    use egui::accesskit::Toggled;

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("title-screen".into())?;
    let context = egui::Context::default();
    context.enable_accesskit();
    let draw = |editor: &mut Editor, events| {
        let mut active_widget = None;
        let output = context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.hierarchy(ui);
                let mut widgets = for_authoring_scene(
                    &editor.session,
                    &editor.selected,
                    &[],
                    &editor.ui_authoring,
                    editor.hierarchy_ui_page(),
                    false,
                )
                .unwrap();
                widgets.rebuild(ui, "");
                active_widget = widgets
                    .active_index()
                    .and_then(|index| widgets.rows[index].kind.widget());
            },
        );
        (output, active_widget)
    };
    let click = |editor: &mut Editor, label| {
        let (output, _) = draw(editor, Vec::new());
        let pos = text_center(&output, label);
        draw(
            editor,
            vec![egui::Event::PointerMoved(pos), primary(pos, true)],
        );
        draw(editor, vec![primary(pos, false)]);
    };
    let selected_labels = |output: egui::FullOutput| {
        output
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .into_iter()
            .filter_map(|(_, node)| match node.toggled() {
                Some(Toggled::True) => node.label().map(str::to_owned),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    click(&mut editor, "UI Document");
    let (document_selected, _) = draw(&mut editor, Vec::new());
    assert_eq!(selected_labels(document_selected), ["UI Document"]);

    click(&mut editor, "Add UI");
    click(&mut editor, "Label");
    let (widget_selected, active) = draw(&mut editor, Vec::new());
    assert_eq!(selected_labels(widget_selected), ["LABEL (Label)"]);
    let selection = editor.selected_ui_widget().unwrap();
    assert_eq!(active, Some(selection.widget));
    Ok(())
}

#[test]
fn runtime_ui_scene_hierarchy_scrolls_and_selects_a_previously_clipped_widget() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("title-screen".into())?;
    editor.set_ui_preview(None)?;
    for index in 0..18 {
        let entity = serde_json::from_value(serde_json::json!({
            "id": format!("scenery-{index}"),
            "name": format!("Scenery {index}"),
        }))?;
        editor.apply_edit(EditCommand::CreateEntity {
            scene: "title-screen".into(),
            entity,
        })?;
    }
    editor.entities.clear_selection();
    let revision = editor.session.revision();
    let context = egui::Context::default();
    let draw_in = |editor: &mut Editor, events, compact| {
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(440.0, 340.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    if compact {
                        let pane = egui::Rect::from_min_size(
                            ui.available_rect_before_wrap().min,
                            egui::vec2(90.0, 61.0),
                        );
                        ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                            let clip =
                                egui::Rect::from_min_max(pane.min, pane.max + egui::vec2(0.0, 6.0));
                            ui.shrink_clip_rect(clip);
                            editor.hierarchy(ui);
                        });
                    } else {
                        editor.hierarchy(ui);
                    }
                });
            },
        )
    };
    let draw = |editor: &mut Editor, events| draw_in(editor, events, false);
    let click_in = |editor: &mut Editor, pos, compact| {
        draw_in(
            editor,
            vec![egui::Event::PointerMoved(pos), primary(pos, true)],
            compact,
        );
        draw_in(editor, vec![primary(pos, false)], compact);
    };
    let click = |editor: &mut Editor, pos| click_in(editor, pos, false);
    let initial = draw(&mut editor, Vec::new());
    assert!(text_position(&initial, "Quit game").is_none());
    assert!(text_position(&initial, "UI Document").is_none());
    let scenery = text_center(&initial, "Scenery 0");
    click(&mut editor, scenery);
    assert_eq!(editor.entities.selected(), Some("scenery-0"));
    click(&mut editor, text_center(&initial, "Show UI Document"));
    assert!(editor.runtime_ui_preview().is_some());
    assert!(editor.entities.selected().is_none());
    draw(&mut editor, Vec::new());
    assert!(text_position(&draw(&mut editor, Vec::new()), "UI Document").is_some());
    let wheel = || egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -100.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    let mut scrolled = draw(&mut editor, Vec::new());
    for _ in 0..5 {
        if text_position(&scrolled, "Quit game").is_some() {
            break;
        }
        draw(
            &mut editor,
            vec![egui::Event::PointerMoved(scenery), wheel()],
        );
        scrolled = draw(&mut editor, Vec::new());
    }
    let quit = text_center(&scrolled, "Quit game");
    click(&mut editor, quit);
    assert_eq!(editor.inspect_ui_authoring()?["selection"]["widget"], 6);
    assert_eq!(editor.entities.selected(), None);
    assert!(editor.ui_inspector_active());
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    draw(&mut editor, vec![key(egui::Key::Home)]);
    assert_eq!(editor.entities.selected(), Some("floor"));
    assert!(text_position(&draw(&mut editor, Vec::new()), "Scenery 0").is_some());
    draw(&mut editor, vec![key(egui::Key::End)]);
    assert!(editor.entities.selected().is_none());
    assert!(editor.selected_ui_widget().is_none());
    assert!(matches!(
        editor
            .ui_authoring
            .document_focus
            .as_ref()
            .map(|focus| &focus.row),
        Some(FocusRow::References)
    ));

    let output = draw(&mut editor, Vec::new());
    let filter = text_center(&output, "Filter hierarchy");
    draw(&mut editor, vec![primary(filter, true)]);
    draw(&mut editor, vec![primary(filter, false)]);
    let filtered = draw(&mut editor, vec![egui::Event::Text("quit".into())]);
    assert!(text_position(&filtered, "Scenery 0").is_none());
    assert!(text_position(&filtered, "Quit game").is_some());

    let compact = draw_in(&mut editor, Vec::new(), true);
    assert!(text_position(&compact, "Show UI Document").is_none());
    click_in(&mut editor, text_center(&compact, "…"), true);
    let actions = draw_in(&mut editor, Vec::new(), true);
    assert!(text_position(&actions, "Add UI…").is_some());
    click_in(&mut editor, text_center(&actions, "Show UI Document"), true);
    draw_in(&mut editor, Vec::new(), true);
    let revealed = draw_in(&mut editor, Vec::new(), true);
    assert!(text_position(&revealed, "Show UI Document").is_none());
    assert!(revealed.shapes.iter().any(|clipped| matches!(
        &clipped.shape,
        egui::Shape::Text(text) if text.galley.text() == "UI" && !text.galley.elided
    )));
    let selection_fill = context.style_of(context.theme()).visuals.selection.bg_fill;
    let selected_row = revealed
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(row) if row.fill == selection_fill => {
                Some((row.rect, clipped.clip_rect))
            }
            _ => None,
        });
    let (row, clip) = selected_row.expect("the revealed document should paint a selection row");
    assert!(
        clip.contains_rect(row),
        "selected document {row:?} is clipped by {clip:?}"
    );
    assert!(matches!(
        editor
            .ui_authoring
            .document_focus
            .as_ref()
            .map(|focus| &focus.row),
        Some(FocusRow::Document)
    ));
    assert!(matches!(
        editor.ui_authoring.reveal_document_section,
        Some(DocumentSection::Document)
    ));
    assert_eq!(editor.session.revision(), revision);
    Ok(())
}

#[test]
fn runtime_ui_hierarchy_context_creates_a_child_of_the_clicked_container() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("title-screen".into())?;
    editor.open_ui_authoring()?;
    let context = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.hierarchy(ui);
            },
        )
    };
    let click = |editor: &mut Editor, pos, kind| {
        draw(
            editor,
            vec![egui::Event::PointerMoved(pos), button(pos, kind, true)],
        );
        draw(editor, vec![button(pos, kind, false)])
    };
    let before = editor.inspect_ui_authoring()?;
    let initial = draw(&mut editor, Vec::new());
    let column = text_center(&initial, "Column");
    click(&mut editor, column, egui::PointerButton::Secondary);
    let menu = draw(&mut editor, Vec::new());
    assert!(text_position(&menu, "Add child").is_some());
    let add_button = text_center(&menu, "Button");
    click(&mut editor, add_button, egui::PointerButton::Primary);
    let after = editor.inspect_ui_authoring()?;
    let widget = after["selection"]["widget"].as_u64().unwrap();
    let added = after["document"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == widget)
        .unwrap();
    assert_eq!(added["parent"], 2);
    assert_eq!(added["text"], "BUTTON");
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(
        editor.inspect_ui_authoring()?["document"],
        before["document"]
    );
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn runtime_ui_hierarchy_drag_reorders_title_buttons_and_keeps_selection() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("title-screen".into())?;
    editor.open_ui_authoring()?;
    let before = editor.inspect_ui_authoring()?;
    let context = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(640.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.ui_authoring_panel(ui),
        )
    };
    draw(&mut editor, Vec::new());
    let initial = draw(&mut editor, Vec::new());
    let from = text_center(&initial, "Settings");
    let to = text_center(&initial, "Enter workshop") - egui::vec2(0., 4.);
    draw(
        &mut editor,
        vec![egui::Event::PointerMoved(from), primary(from, true)],
    );
    draw(&mut editor, vec![egui::Event::PointerMoved(to)]);
    assert_eq!(
        editor.inspect_ui_authoring()?["document"],
        before["document"]
    );
    draw(&mut editor, vec![primary(to, false)]);
    let after = editor.inspect_ui_authoring()?;
    assert!(editor.error.is_none(), "{:?}", editor.error);
    assert_eq!(after["selection"]["widget"], 5);
    assert!(!editor.ui_authoring.show_widget_properties);
    let y = |inspection: &Value, id: u32| {
        inspection["preview"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap()["bounds"]["min"][1]
            .as_f64()
            .unwrap()
    };
    assert!(y(&before, 4) < y(&before, 5));
    assert!(y(&after, 5) < y(&after, 4));
    assert_eq!(after["preview"]["focus"], before["preview"]["focus"]);
    editor.apply_edit(EditCommand::Undo {})?;
    let restored = editor.inspect_ui_authoring()?;
    assert_eq!(restored["document"], before["document"]);
    assert_eq!(restored["preview"], before["preview"]);
    assert!(!editor.session.can_undo());
    Ok(())
}
