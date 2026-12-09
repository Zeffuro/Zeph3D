use anyhow::Result;
use eframe::egui;

use super::{DocumentSection, Editor, primary, shared_ui_editor, text_center, text_position};

#[test]
fn runtime_ui_shared_scene_identity_shows_full_elided_hierarchy_captions_on_hover() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    let revision = editor.session.revision();
    let hierarchy = egui::Context::default();
    let mut time = 0.0;
    let mut draw = |width, elapsed, events| {
        time += elapsed;
        let mut input = input(650.0, events);
        input.time = Some(time);
        hierarchy.run_ui(input, |ui| {
            let pane = egui::Rect::from_min_size(
                ui.available_rect_before_wrap().min,
                egui::vec2(width, 545.0),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                ui.shrink_clip_rect(pane);
                editor.hierarchy(ui);
            });
        })
    };
    for caption in ["UI Document", "Used by 2 scenes"] {
        let pos = text_center(&draw(650.0, 0.02, Vec::new()), caption);
        draw(
            650.0,
            0.02,
            vec![egui::Event::PointerMoved(pos), primary(pos, true)],
        );
        draw(650.0, 0.02, vec![primary(pos, false)]);
    }

    for caption in ["Confirmation", "Used by 2 scenes", "Lantern Courtyard"] {
        let narrow = draw(108.0, 0.25, vec![egui::Event::PointerGone]);
        let pos = caption_center(&narrow, caption, true)
            .unwrap_or_else(|| panic!("Missing elided caption {caption}"));
        assert!(caption_center(&narrow, caption, false).is_none());
        draw(108.0, 0.02, vec![egui::Event::PointerMoved(pos)]);
        draw(108.0, 0.75, Vec::new());
        let hovered = draw(108.0, 0.25, Vec::new());
        assert!(
            caption_center(&hovered, caption, false).is_some(),
            "Missing full tooltip for {caption}"
        );
        assert!(caption_center(&hovered, caption, true).is_some());
    }
    assert_eq!(editor.selected, "garden");
    assert_eq!(editor.session.revision(), revision);
    assert!(!editor.session.can_undo());
    Ok(())
}

fn caption_center(output: &egui::FullOutput, caption: &str, elided: bool) -> Option<egui::Pos2> {
    output.shapes.iter().find_map(|clipped| {
        let egui::Shape::Text(text) = &clipped.shape else {
            return None;
        };
        let rect = text.visual_bounding_rect();
        (text.galley.text() == caption
            && text.galley.elided == elided
            && clipped.clip_rect.contains_rect(rect))
        .then_some(rect.center())
    })
}

#[test]
fn runtime_ui_shared_scene_identity_distinguishes_duplicate_titles() -> Result<()> {
    let root = tempfile::tempdir()?;
    let title = "The Lantern Trail through the Northern Workshop";
    let mut editor = shared_ui_editor(root.path(), title, title)?;
    let garden = format!("{title} (garden)");
    let courtyard = format!("{title} (courtyard)");
    let revision = editor.session.revision();

    let hierarchy = egui::Context::default();
    hierarchy.enable_accesskit();
    let draw_hierarchy = |editor: &mut Editor, width, events| {
        hierarchy.run_ui(input(width, events), |ui| {
            editor.hierarchy(ui);
        })
    };
    let click_hierarchy = |editor: &mut Editor, width, caption: &str| {
        let pos = text_center(&draw_hierarchy(editor, width, Vec::new()), caption);
        draw_hierarchy(
            editor,
            width,
            vec![egui::Event::PointerMoved(pos), primary(pos, true)],
        );
        draw_hierarchy(editor, width, vec![primary(pos, false)]);
    };
    click_hierarchy(&mut editor, 650.0, "UI Document");
    click_hierarchy(&mut editor, 650.0, "Used by 2 scenes");
    let wide = draw_hierarchy(&mut editor, 650.0, Vec::new());
    let compact = draw_hierarchy(&mut editor, 228.0, Vec::new());
    for (id, caption) in [("garden", &garden), ("courtyard", &courtyard)] {
        assert!(text_position(&wide, caption).is_some());
        assert!(text_position(&compact, id).is_some());
        assert_eq!(
            accessible_id(&wide, caption, None),
            accessible_id(&compact, caption, None),
        );
    }

    let toolbar = egui::Context::default();
    toolbar.enable_accesskit();
    let inspector = egui::Context::default();
    inspector.enable_accesskit();
    let usage = format!("{garden}\n{courtyard}");
    let draw_toolbar = |editor: &mut Editor, width, events| {
        toolbar.run_ui(input(width, events), |ui| {
            ui.horizontal_wrapped(|ui| editor.ui_canvas_toolbar(ui));
        })
    };
    for (id, caption) in [("garden", &garden), ("courtyard", &courtyard)] {
        click_hierarchy(&mut editor, 228.0, id);
        assert_eq!(editor.selected, id);
        editor.open_ui_authoring()?;

        let wide = draw_toolbar(&mut editor, 650.0, Vec::new());
        assert!(text_center(&wide, caption).x < text_center(&wide, "Shared UI").x);
        let compact = draw_toolbar(&mut editor, 228.0, Vec::new());
        let pos = text_center(&compact, id);
        let help = format!("Edit the UI attachment and startup page for {caption}");
        assert_eq!(
            accessible_id(&wide, caption, Some(&help)),
            accessible_id(&compact, caption, Some(&help)),
        );
        draw_toolbar(
            &mut editor,
            228.0,
            vec![egui::Event::PointerMoved(pos), primary(pos, true)],
        );
        draw_toolbar(&mut editor, 228.0, vec![primary(pos, false)]);
        assert_eq!(editor.selected, id);
        assert!(matches!(
            editor.ui_authoring.reveal_document_section,
            Some(DocumentSection::Scene)
        ));
        let settings = inspector.run_ui(input(425.0, Vec::new()), |ui| {
            editor.ui_authoring_inspector(ui);
        });
        accessible_id(&settings, "Document edits apply to 2 scenes.", Some(&usage));
        accessible_id(&settings, "This scene", Some(caption));
    }

    click_hierarchy(&mut editor, 650.0, "Filter hierarchy");
    let filtered = draw_hierarchy(&mut editor, 650.0, vec![egui::Event::Text("garden".into())]);
    assert!(text_position(&filtered, &garden).is_some());
    assert!(text_position(&filtered, &courtyard).is_none());
    assert_eq!(editor.session.revision(), revision);
    assert!(!editor.session.can_undo());
    Ok(())
}

fn input(width: f32, events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        focused: true,
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, 545.0),
        )),
        events,
        ..Default::default()
    }
}

fn accessible_id(
    output: &egui::FullOutput,
    caption: &str,
    description: Option<&str>,
) -> egui::accesskit::NodeId {
    output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find_map(|(id, node)| {
            (node.label().or_else(|| node.value()) == Some(caption)
                && node.description() == description)
                .then_some(*id)
        })
        .unwrap_or_else(|| panic!("Missing accessible caption {caption}"))
}
