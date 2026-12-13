use super::{Editor, Layer, Result, egui, primary, shared_ui_editor, text_center};
use egui::accesskit::Role;

#[test]
fn shared_pause_canvas_keeps_both_scene_names_and_two_control_rows() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    editor.activate_scene_tab("courtyard".into())?;
    editor.open_ui_authoring()?;
    let mut preview = editor.runtime_ui_preview().unwrap();
    preview.layer = Layer::Pause;
    editor.set_ui_preview(Some(preview))?;
    let ctx = egui::Context::default();
    for scale in [1.25, 1.5, 2.0] {
        ctx.set_pixels_per_point(scale);
        for width in [249.0, 256.0, 320.0] {
            let frame = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                ui.shrink_clip_rect(ui.max_rect());
                ui.horizontal_wrapped(|ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    assert!(editor.ui_canvas_toolbar(ui));
                });
            });
            for label in [
                "Lantern Courtyard",
                "Shared UI",
                "Pause",
                "960 × 600",
                "Test UI",
                "−",
                "Fit",
                "+",
            ] {
                let center = text_center(&frame, label);
                assert!(
                    center.y < 42.0,
                    "{label} at {width} points and {scale}x: {center:?}"
                );
                assert!(
                    frame.shapes.iter().any(|shape| matches!(
                        &shape.shape, egui::Shape::Text(t)
                        if t.galley.text() == label && !t.galley.elided
                            && shape.clip_rect.contains_rect(t.visual_bounding_rect())
                    )),
                    "Clipped {label} at {width} points and {scale}x"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn compact_widget_canvas_fits_shared_pause_controls_in_two_rows() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    editor.open_ui_authoring()?;
    let mut preview = editor.runtime_ui_preview().unwrap();
    preview.layer = Layer::Pause;
    editor.set_ui_preview(Some(preview))?;
    let ctx = egui::Context::default();
    for scale in [1.25, 1.5, 2.0] {
        ctx.set_pixels_per_point(scale);
        let frame = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(256.0);
            ui.shrink_clip_rect(ui.max_rect());
            ui.horizontal_wrapped(|ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                assert!(editor.ui_canvas_toolbar(ui));
            });
        });
        for label in [
            "Signal Garden",
            "Shared UI",
            "Pause",
            "960 × 600",
            "Test UI",
            "−",
            "Fit",
            "+",
        ] {
            let pos = text_center(&frame, label);
            assert!(pos.y < 42.0, "{label} at {scale}x: {pos:?}");
        }
    }
    Ok(())
}

#[test]
fn canvas_pickers_fit_the_dock_and_only_change_the_preview() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    editor.activate_scene_tab("courtyard".into())?;
    editor.open_ui_authoring()?;
    let revision = editor.session.revision();
    let before = editor.session.manifest_json()?;
    let context = egui::Context::default();
    context.enable_accesskit();
    context.all_styles_mut(|style| style.animation_time = 0.0);
    let draw = |editor: &mut Editor, width, events| {
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(920.0, 620.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let pane =
                    egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(width, 152.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                    ui.shrink_clip_rect(pane);
                    ui.horizontal_wrapped(|ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        assert!(editor.ui_canvas_toolbar(ui));
                    });
                });
            },
        )
    };
    for width in [250.0, 208.0, 325.0, 540.0, 850.0] {
        let frame = draw(&mut editor, width, vec![]);
        let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
        let pickers: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::ComboBox)
            .collect();
        assert_eq!(pickers.len(), 2);
        for (_, node) in &pickers {
            let rect = node.bounds().unwrap();
            assert!(
                rect.x0 >= 20.0 && rect.x1 <= f64::from(20.0 + width),
                "Clipped picker at {width}: {rect:?}"
            );
        }
        for (label, value) in [
            ("Page to design", "HUD"),
            ("Canvas resolution", "960 × 600"),
        ] {
            assert!(
                pickers
                    .iter()
                    .any(|(_, n)| n.label() == Some(label) && n.value() == Some(value)),
                "{pickers:?}"
            );
        }
        for label in ["Shared UI", "Test UI", "Fit", "+"] {
            let center = text_center(&frame, label);
            assert!(center.y < 140.0, "No canvas space below {label} at {width}");
        }
    }

    let click = |editor: &mut Editor, label| {
        let pos = text_center(&draw(editor, 250.0, vec![]), label);
        draw(
            editor,
            250.0,
            vec![egui::Event::PointerMoved(pos), primary(pos, true)],
        );
        draw(editor, 250.0, vec![primary(pos, false)]);
    };
    click(&mut editor, "HUD");
    click(&mut editor, "Pause");
    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Pause);
    click(&mut editor, "960 × 600");
    click(&mut editor, "1280 × 720");
    let preview = editor.runtime_ui_preview().unwrap();
    assert_eq!([preview.width, preview.height], [1280, 720]);
    assert_eq!(preview.layer, Layer::Pause);
    assert_eq!(editor.session.revision(), revision);
    assert!(!editor.session.can_undo());
    assert!(editor.session.manifest_json()? == before);
    Ok(())
}
