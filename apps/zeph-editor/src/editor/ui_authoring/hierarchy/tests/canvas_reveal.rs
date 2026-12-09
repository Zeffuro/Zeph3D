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
        let settings_row = painted_caption(&revealed, &settings, true)
            .expect("the Settings row should elide the caption");
        let revealed = reveal(&mut editor, quit_point);
        assert_eq!(editor.selected_ui_widget().unwrap().widget, widget);
        assert_selected_caption(&revealed, &quit);
        assert_selected_row_fits(&context, &revealed);
        let quit_row =
            painted_caption(&revealed, &quit, true).expect("the Quit row should elide the caption");
        assert_eq!(
            settings_row.galley.rows[0].text(),
            quit_row.galley.rows[0].text(),
            "narrow sibling rows should have identical visible prefixes at {zoom}x zoom",
        );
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

    let context = egui::Context::default();
    let draw = |editor: &mut Editor| {
        let reveal = editor.take_ui_page_reveal();
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(260.0, 130.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let pane = egui::Rect::from_min_size(
                        ui.available_rect_before_wrap().min,
                        egui::vec2(228.0, 32.0),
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
    assert!(text_position(&draw(&mut editor), "BACK").is_none());
    assert_eq!(editor.pick_ui_widget(point)?["hit"], widget);
    let _ = draw(&mut editor);
    for _ in 0..2 {
        let settled = draw(&mut editor);
        assert!(text_position(&settled, "BACK").is_some());
        assert_selected_row_fits(&context, &settled);
    }
    assert_eq!(editor.session.revision(), revision);
    Ok(())
}

fn assert_selected_row_fits(context: &egui::Context, output: &egui::FullOutput) {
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
