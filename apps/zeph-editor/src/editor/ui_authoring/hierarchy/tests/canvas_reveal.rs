use std::{cell::Cell, path::Path};

use anyhow::Result;
use eframe::egui::{self, accesskit::Toggled};
use zeph_render::editing::{EditSession, RuntimeUiEdit};
use zeph_ui::Layer;

use super::{
    attached_document, for_authoring_scene, primary, scene_startup_page, text_center, text_position,
};
use crate::editor::{
    Editor,
    ui_authoring::canvas::{canvas_point, canvas_rect},
};
use crate::preview::PreviewSettings;

#[test]
fn runtime_ui_canvas_pick_reveals_same_page_widget_in_compact_hierarchy() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("title-screen".into())?;
    editor.open_ui_authoring()?;
    let revision = editor.session.revision();

    let canvas = egui::Rect::from_min_size(egui::pos2(265.0, 25.0), egui::vec2(480.0, 300.0));
    let widget = 6;
    let canvas_point_for = |editor: &mut Editor, widget| -> Result<_> {
        let (scene, id, document) = attached_document(&editor.session, &editor.selected).unwrap();
        let inspection =
            editor
                .ui_authoring
                .preview(id, document, scene_startup_page(scene, document))?;
        let size = inspection.settings.dimensions();
        let item = inspection
            .items
            .iter()
            .find(|item| item.id == widget)
            .unwrap();
        let point = canvas_rect(canvas, size, item.bounds).center();
        assert_eq!(
            inspection.widget_at(canvas_point(canvas, point, size)),
            Some(widget)
        );
        Ok(point)
    };
    let point = canvas_point_for(&mut editor, widget)?;

    let context = egui::Context::default();
    context.enable_accesskit();
    let time = Cell::new(0.0);
    let draw = |editor: &mut Editor, events| {
        time.set(time.get() + 0.125);
        context.run_ui(
            egui::RawInput {
                focused: true,
                time: Some(time.get()),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(780.0, 360.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let pane = egui::Rect::from_min_size(
                        ui.available_rect_before_wrap().min,
                        egui::vec2(228.0, 88.0),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                        ui.shrink_clip_rect(pane);
                        editor.hierarchy(ui);
                    });
                    let response = ui.interact(
                        canvas,
                        egui::Id::new("canvas reveal test"),
                        egui::Sense::click_and_drag(),
                    );
                    editor.interact_ui_canvas(ui, &response, canvas).unwrap();
                });
            },
        )
    };
    let click = |editor: &mut Editor, point| {
        draw(
            editor,
            vec![egui::Event::PointerMoved(point), primary(point, true)],
        );
        draw(editor, vec![primary(point, false)]);
    };
    let initial = draw(&mut editor, Vec::new());
    click(&mut editor, text_center(&initial, "…"));
    let actions = draw(&mut editor, Vec::new());
    click(&mut editor, text_center(&actions, "Collapse all"));
    let collapsed = draw(&mut editor, Vec::new());
    assert!(text_position(&collapsed, "Pause").is_none());
    assert!(text_position(&collapsed, "Quit game").is_none());

    click(&mut editor, point);
    let _ = draw(&mut editor, Vec::new());
    let revealed = draw(&mut editor, Vec::new());
    let selection = editor.selected_ui_widget().unwrap();
    assert_eq!(selection.document.as_str(), "ui/title-screen");
    assert_eq!(selection.widget, widget);
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    assert!(text_position(&revealed, "Quit game").is_some());

    assert_selected_caption(&revealed, "Quit game");
    assert_selected_row_fits(&context, &revealed);
    assert_eq!(editor.session.revision(), revision);

    let prefix = "Ausfuehrliche Anzeigeeinstellungen fuer den unteren Werkstattbereich ";
    let settings = format!("{prefix}uebernehmen");
    let quit = format!("{prefix}verwerfen");
    let document = selection.document.clone();
    for (widget, caption) in [(5, &settings), (widget, &quit)] {
        editor.apply_ui_panel_edit(
            document.clone(),
            RuntimeUiEdit::SetText {
                widget,
                text: caption.clone(),
            },
        )?;
    }
    let revision = editor.session.revision();
    let settings_point = canvas_point_for(&mut editor, 5)?;
    let quit_point = canvas_point_for(&mut editor, widget)?;
    let reveal = |editor: &mut Editor, point| {
        click(editor, point);
        draw(editor, Vec::new());
        draw(editor, Vec::new())
    };
    for zoom in [1.25, 1.5, 2.0] {
        context.set_zoom_factor(zoom);
        draw(&mut editor, vec![egui::Event::PointerGone]);
        let revealed = reveal(&mut editor, settings_point);
        assert_eq!(context.zoom_factor(), zoom);
        assert_selected_caption(&revealed, &settings);
        let settings_row = selected_row_text(&context, &revealed);
        assert!(painted_caption(&revealed, &settings, false).is_none());
        let revealed = reveal(&mut editor, quit_point);
        assert_eq!(editor.selected_ui_widget().unwrap().widget, widget);
        assert_selected_caption(&revealed, &quit);
        assert_selected_row_fits(&context, &revealed);
        let quit_row = selected_row_text(&context, &revealed);
        let visible_settings = settings_row.galley.rows[0].text();
        let visible_quit = quit_row.galley.rows[0].text();
        assert_ne!(
            visible_settings, visible_quit,
            "sibling captions at {zoom}x"
        );
        assert!(
            visible_settings.contains("uebernehmen"),
            "{visible_settings}"
        );
        assert!(visible_quit.contains("verwerfen"), "{visible_quit}");
        assert!(painted_caption(&revealed, &quit, false).is_none());
        draw(
            &mut editor,
            vec![egui::Event::PointerMoved(
                quit_row.visual_bounding_rect().center(),
            )],
        );
        for _ in 0..7 {
            draw(&mut editor, Vec::new());
        }
        let hovered = draw(&mut editor, Vec::new());
        assert!(
            painted_caption(&hovered, &quit, false).is_some(),
            "hover should paint the complete Quit caption at {zoom}x zoom",
        );
        assert!(painted_caption(&hovered, &settings, false).is_none());
        assert!(painted_caption(&hovered, "Button", false).is_some());
        assert_selected_caption(&hovered, &quit);
        assert_eq!(editor.session.revision(), revision);
    }
    Ok(())
}

#[test]
fn runtime_ui_canvas_pick_keeps_generated_hierarchy_row_visible() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("runtime-ui".into())?;
    editor.set_ui_preview(Some(PreviewSettings {
        layer: Layer::Confirm,
        ..Default::default()
    }))?;
    let revision = editor.session.revision();
    let widget = 35;
    let point = {
        let (scene, id, document) = attached_document(&editor.session, &editor.selected).unwrap();
        let inspection =
            editor
                .ui_authoring
                .preview(id, document, scene_startup_page(scene, document))?;
        let bounds = inspection
            .items
            .iter()
            .find(|item| item.id == widget)
            .unwrap()
            .bounds;
        [
            (bounds.min[0] + bounds.max[0]) * 0.5,
            (bounds.min[1] + bounds.max[1]) * 0.5,
        ]
    };

    for height in [32.0, 280.0] {
        let context = egui::Context::default();
        let panel_height = Cell::new(height);
        let draw = |editor: &mut Editor| {
            let reveal = editor.take_ui_page_reveal();
            context.run_ui(
                egui::RawInput {
                    focused: true,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(260.0, 320.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let pane = egui::Rect::from_min_size(
                            ui.available_rect_before_wrap().min,
                            egui::vec2(228.0, panel_height.get()),
                        );
                        ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                            ui.shrink_clip_rect(pane);
                            let mut widgets = for_authoring_scene(
                                &editor.session,
                                &editor.selected,
                                &[],
                                &editor.ui_authoring,
                                editor.hierarchy_ui_page(),
                                false,
                            )
                            .unwrap();
                            assert!(widgets.show_document_only(ui, reveal).is_none());
                        });
                    });
                },
            )
        };
        if height == 32.0 {
            assert!(text_position(&draw(&mut editor), "BACK").is_none());
        }
        assert_eq!(editor.pick_ui_widget(point)?["hit"], widget);
        let _ = draw(&mut editor);
        assert_selected_row_fits(&context, &draw(&mut editor));
        panel_height.set(32.0);
        for _ in 0..2 {
            let settled = draw(&mut editor);
            assert!(text_position(&settled, "BACK").is_some());
            assert_selected_row_fits(&context, &settled);
        }
    }
    assert_eq!(editor.session.revision(), revision);
    Ok(())
}

#[test]
fn runtime_ui_hierarchy_keeps_a_visible_selection_through_resize() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scratch = tempfile::tempdir()?;
    let mut editor = Editor::from_session(EditSession::load(&root)?, scratch.path(), None);
    editor.activate_scene_tab("title-screen".into())?;
    editor.open_ui_authoring()?;
    let revision = editor.session.revision();
    let point = {
        let (scene, id, document) = attached_document(&editor.session, &editor.selected).unwrap();
        let inspection =
            editor
                .ui_authoring
                .preview(id, document, scene_startup_page(scene, document))?;
        let bounds = inspection
            .items
            .iter()
            .find(|item| item.id == 6)
            .unwrap()
            .bounds;
        [
            (bounds.min[0] + bounds.max[0]) * 0.5,
            (bounds.min[1] + bounds.max[1]) * 0.5,
        ]
    };
    let context = egui::Context::default();
    context.enable_accesskit();
    context.all_styles_mut(|style| style.animation_time = 0.0);
    let draw = |editor: &mut Editor, size, events| {
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ui| {
                editor.hierarchy(ui);
            },
        )
    };
    let large = egui::vec2(210.0, 372.0);
    let small = egui::vec2(92.0, 81.0);
    let settle = |editor: &mut Editor, size| {
        draw(editor, size, vec![]);
        draw(editor, size, vec![])
    };
    assert_eq!(editor.pick_ui_widget(point)?["hit"], 6);
    let first = settle(&mut editor, large);
    assert_selected_caption(&first, "Quit game");
    assert_selected_row_fits(&context, &first);
    for (zoom, size) in [
        (1.25, egui::vec2(157.0, 230.0)),
        (1.5, egui::vec2(119.0, 167.0)),
        (2.0, small),
    ] {
        context.set_zoom_factor(zoom);
        let frame = settle(&mut editor, size);
        assert_selected_caption(&frame, "Quit game");
        assert_selected_row_fits(&context, &frame);
    }
    for _ in 0..5 {
        draw(
            &mut editor,
            small,
            vec![
                egui::Event::PointerMoved(egui::pos2(40.0, 69.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, 1.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                },
            ],
        );
    }
    for _ in 0..30 {
        if !context.input(|i| i.is_scrolling()) {
            break;
        }
        draw(&mut editor, small, vec![]);
    }
    assert!(!context.input(|i| i.is_scrolling()));
    for size in [small, egui::vec2(115.0, 109.0)] {
        let frame = settle(&mut editor, size);
        assert!(text_position(&frame, "Quit game").is_none());
    }
    assert_eq!(editor.selected_ui_widget().unwrap().widget, 6);
    assert_eq!(editor.pick_ui_widget(point)?["hit"], 6);
    let again = settle(&mut editor, small);
    assert_selected_caption(&again, "Quit game");
    assert_selected_row_fits(&context, &again);
    assert_eq!(editor.session.revision(), revision);
    Ok(())
}

fn assert_selected_row_fits(context: &egui::Context, output: &egui::FullOutput) {
    let _ = selected_row_text(context, output);
}

fn selected_row_text<'a>(
    context: &egui::Context,
    output: &'a egui::FullOutput,
) -> &'a egui::epaint::TextShape {
    let selection_fill = context.style_of(context.theme()).visuals.selection.bg_fill;
    let (row, clip) = output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(row) if row.fill == selection_fill => {
                Some((row.rect, clipped.clip_rect))
            }
            _ => None,
        })
        .expect("the selected widget should paint a Hierarchy row");
    assert!(
        clip.contains_rect(row),
        "selected widget {row:?} is clipped by {clip:?}"
    );
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text)
                if row.contains_rect(text.visual_bounding_rect())
                    && clipped.clip_rect.contains_rect(text.visual_bounding_rect()) =>
            {
                Some(text)
            }
            _ => None,
        })
        .expect("selected caption fits inside its visible row")
}

fn assert_selected_caption(output: &egui::FullOutput, caption: &str) {
    let labels: Vec<_> = output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, node)| match node.toggled() {
            Some(Toggled::True) => node.label(),
            _ => None,
        })
        .collect();
    assert_eq!(labels, [format!("{caption} (Button)")]);
}

fn painted_caption<'a>(
    output: &'a egui::FullOutput,
    caption: &str,
    elided: bool,
) -> Option<&'a egui::epaint::TextShape> {
    output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text)
                if text.galley.text() == caption
                    && text.galley.elided == elided
                    && clipped.clip_rect.contains_rect(text.visual_bounding_rect()) =>
            {
                Some(text)
            }
            _ => None,
        })
}
