use super::*;
use egui::accesskit::Toggled;

#[test]
fn compact_hierarchy_keeps_pause_name_and_disclosure_separate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let editor = shared_ui_editor(dir.path(), "Garden", "Courtyard")?;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let draw = |width: f32, events| {
        ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(width);
                ui.shrink_clip_rect(ui.max_rect());
                let mut widgets = for_authoring_scene(
                    &editor.session,
                    "garden",
                    &[],
                    &editor.ui_authoring,
                    Some(Layer::Pause),
                    false,
                )
                .unwrap();
                widgets.rebuild(ui, "");
                let selected = widgets.active_index().unwrap();
                assert!(matches!(
                    widgets.rows[selected].kind,
                    RowKind::Page(Layer::Pause)
                ));
                assert!(widgets.show_row(ui, selected, false).is_none());
            },
        )
    };
    let selected_page = |output: &egui::FullOutput| {
        output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(id, node)| {
                (node.label() == Some("Pause") && node.toggled() == Some(Toggled::True))
                    .then_some(*id)
            })
            .expect("selected Pause page")
    };
    for scale in [1.25, 1.5, 2.0] {
        ctx.set_pixels_per_point(scale);
        let wide = draw(240.0, vec![]);
        let compact = draw(64.0, vec![]);
        let title = compact
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == "Pause" => Some((t, shape.clip_rect)),
                _ => None,
            })
            .expect("visible Pause page");
        assert!(
            !title.0.galley.elided && title.1.contains_rect(title.0.visual_bounding_rect()),
            "missing Pause name at {scale}x"
        );
        assert_eq!(selected_page(&wide), selected_page(&compact));
    }
    let has = |frame: &egui::FullOutput, label: &str| {
        frame
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some(label))
    };
    let before = draw(64.0, vec![]);
    let point = egui::pos2(8.0, 11.0);
    draw(
        64.0,
        vec![egui::Event::PointerMoved(point), primary(point, true)],
    );
    draw(64.0, vec![primary(point, false)]);
    let after = draw(64.0, vec![]);
    assert_ne!(has(&before, "Expand"), has(&after, "Expand"));
    assert_ne!(has(&before, "Collapse"), has(&after, "Collapse"));
    assert_eq!(selected_page(&before), selected_page(&after));
    Ok(())
}

fn button_session(nodes: Value) -> Result<EditSession> {
    widget_session(nodes, json!([]))
}

fn widget_session(nodes: Value, layers: Value) -> Result<EditSession> {
    let manifest = serde_json::to_vec(&json!({
        "version": 1, "title": "Lantern Trail", "default_scene": "garden",
        "scenes": [{
            "id": "garden", "title": "Signal Garden", "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": []},
            "runtime_ui": {"document": "ui/shared", "font": "texture/canvas-font"}
        }],
        "runtime_ui_overrides": {
            "ui/shared": {"schema_version": 3, "nodes": nodes, "layers": layers}
        }
    }))?;
    EditSession::read_manifest(manifest.as_slice())
}

#[test]
fn compact_widget_rows_keep_a_readable_pause_caption_and_full_accessible_name() -> Result<()> {
    let session = button_session(json!([
        {"id": 11, "layer": "pause", "kind": {"type": "button", "intent": "resume"},
         "text": "Continue the trail"},
        {"id": 12, "layer": "pause", "kind": {"type": "label"}, "text": "Con"}
    ]))?;
    let authoring = Authoring {
        selection: Some(WidgetSelection {
            document: AssetId::parse("ui/shared")?,
            widget: 11,
        }),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let draw = |width| {
        ctx.run_ui(Default::default(), |ui| {
            ui.set_width(width);
            ui.shrink_clip_rect(ui.max_rect());
            let mut widgets = for_authoring_scene(
                &session,
                "garden",
                &[],
                &authoring,
                Some(Layer::Pause),
                false,
            )
            .unwrap();
            widgets.rebuild(ui, "");
            let selected = widgets.active_index().unwrap();
            assert_eq!(widgets.rows[selected].depth, 2);
            assert!(widgets.show_row(ui, selected, false).is_none());
            assert_eq!(ui.min_rect().height(), hierarchy_row_height(ui));
        })
    };
    for scale in [1.25, 1.5, 2.0] {
        ctx.set_pixels_per_point(scale);
        let wide = draw(240.0);
        let narrow = draw(64.0);
        assert_eq!(selected_id(&wide), selected_id(&narrow));
        assert_eq!(painted_caption(&wide), "Continue the trail");
        let caption = painted_caption(&narrow);
        assert!(
            caption.starts_with("Con"),
            "visible Pause button at {scale}x was {caption:?}"
        );
    }
    Ok(())
}

#[test]
fn compact_widget_rows_distinguish_siblings_even_when_only_one_row_is_visible() -> Result<()> {
    let session = button_session(json!([
        {"id": 11, "layer": "pause", "kind": {"type": "button", "intent": "resume"},
         "text": "Continue from camp"},
        {"id": 15, "layer": "pause", "kind": {"type": "label"}, "text": "Cone"},
        {"id": 12, "layer": "pause", "kind": {"type": "button", "intent": "resume"},
         "text": "Continue from start"},
        {"id": 13, "layer": "pause", "kind": {"type": "button", "intent": "resume"},
         "text": "Continue from cave"},
        {"id": 14, "layer": "settings", "kind": {"type": "label"}, "text": "Continue from camp"}
    ]))?;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let draw = |width, widget, filter: &str, caption: &str| {
        let authoring = Authoring {
            selection: Some(WidgetSelection {
                document: AssetId::parse("ui/shared").unwrap(),
                widget,
            }),
            ..Default::default()
        };
        let frame = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(width);
            ui.shrink_clip_rect(ui.max_rect());
            let mut rows = for_authoring_scene(
                &session,
                "garden",
                &[],
                &authoring,
                Some(Layer::Pause),
                false,
            )
            .unwrap();
            rows.rebuild(ui, filter);
            assert!(
                rows.show_row(ui, rows.active_index().unwrap(), false)
                    .is_none()
            );
            assert_eq!(ui.min_rect().height(), hierarchy_row_height(ui));
        });
        let name = format!("{caption} (Button)");
        let (id, _) = frame
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(&name) && node.toggled() == Some(Toggled::True))
            .expect("full name on selected row");
        let text = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if s.clip_rect.contains_rect(t.visual_bounding_rect()) => {
                    Some(t.galley.rows[0].text())
                }
                _ => None,
            })
            .expect("visible row text");
        (*id, text)
    };
    for scale in [1.25, 1.5, 2.0] {
        ctx.set_pixels_per_point(scale);
        for (widget, word) in [(11, "camp"), (12, "start"), (13, "cave")] {
            let caption = format!("Continue from {word}");
            let (id, full) = draw(240.0, widget, "", &caption);
            assert_eq!(full, caption);
            for width in [64.0, 79.0] {
                let (narrow_id, text) = draw(width, widget, "", &caption);
                assert_eq!(narrow_id, id);
                assert!(
                    text.contains(word),
                    "{scale}x at {width} points showed {text:?}"
                );
                assert_eq!(draw(width, widget, word, &caption), (id, text));
            }
        }
    }
    Ok(())
}

#[test]
fn compact_widget_rows_resolve_repeated_words_and_long_ids() -> Result<()> {
    let names = [
        "Continue from camp",
        "Continue from start",
        "Continue to camp",
        "Continue to start",
        "Continue to start",
        "Restart from camp",
        "Restart from start",
    ];
    let session = button_session(Value::Array(names.iter().enumerate().map(|(index, text)| {
        json!({"id": 100001 + index, "layer": "pause", "kind": {"type": "label"}, "text": text})
    }).collect()))?;
    let ctx = egui::Context::default();
    for width in [64.0, 79.0] {
        let frame = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(width);
            ui.shrink_clip_rect(ui.max_rect());
            let authoring = Authoring::default();
            let mut rows = for_authoring_scene(
                &session,
                "garden",
                &[],
                &authoring,
                Some(Layer::Pause),
                false,
            )
            .unwrap();
            rows.rebuild(ui, "");
            for (index, row) in rows.rows.iter().enumerate() {
                if row.kind.widget().is_some() {
                    assert!(rows.show_row(ui, index, false).is_none());
                }
            }
        });
        let visible: std::collections::BTreeSet<_> = frame
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) if s.clip_rect.contains_rect(t.visual_bounding_rect()) => {
                    Some(t.galley.rows[0].text())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            visible.len(),
            names.len(),
            "{width} points showed {visible:?}"
        );
    }
    Ok(())
}

#[test]
fn compact_widget_row_avoids_laying_out_a_whole_page_of_similar_labels() -> Result<()> {
    let labels = (1..=512)
        .map(|id| {
            let page = if id > 448 {
                "pause".to_owned()
            } else {
                format!("chapter-{}", (id - 1) / 32)
            };
            let text = if (449..=474).contains(&id) {
                format!("Con{}", char::from(b'A' + (id - 449) as u8))
            } else if id == 475 {
                "Continue the trail".to_owned()
            } else {
                format!("Checkpoint {id}")
            };
            json!({"id": id, "layer": page, "kind": {"type": "label"}, "text": text})
        })
        .collect();
    let layers = (0..14)
        .map(|id| json!({"layer": format!("chapter-{id}")}))
        .collect();
    let session = widget_session(Value::Array(labels), Value::Array(layers))?;
    let ctx = egui::Context::default();
    let frame = ctx.run_ui(Default::default(), |ui| {
        ui.set_width(64.0);
        ui.shrink_clip_rect(ui.max_rect());
        let authoring = Authoring::default();
        let mut rows = for_authoring_scene(
            &session,
            "garden",
            &[],
            &authoring,
            Some(Layer::Pause),
            false,
        )
        .unwrap();
        rows.rebuild(ui, "");
        for id in [475, 512] {
            let last = rows
                .rows
                .iter()
                .position(|row| row.kind.widget() == Some(id))
                .unwrap();
            let before = ui.fonts(|f| f.num_galleys_in_cache());
            assert!(rows.show_row(ui, last, false).is_none());
            let layouts = ui.fonts(|f| f.num_galleys_in_cache()) - before;
            assert!(layouts <= 8, "one visible caption added {layouts} layouts");
        }
    });
    assert!(
        frame
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Text(t)
        if t.galley.rows[0].text().contains("512")))
    );
    Ok(())
}

fn selected_id(output: &egui::FullOutput) -> egui::accesskit::NodeId {
    output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find_map(|(id, node)| {
            (node.label() == Some("Continue the trail (Button)")
                && node.toggled() == Some(Toggled::True))
            .then_some(*id)
        })
        .expect("selected Pause button")
}

fn painted_caption(output: &egui::FullOutput) -> String {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Continue the trail" => {
                assert!(shape.clip_rect.contains_rect(text.visual_bounding_rect()));
                assert_eq!(text.galley.rows.len(), 1);
                Some(text.galley.rows[0].text())
            }
            _ => None,
        })
        .expect("visible Pause button caption")
}
