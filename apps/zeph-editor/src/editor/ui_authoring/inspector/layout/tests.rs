use super::*;

fn search(layout: &mut zeph_ui::Layout, kind: &Widget, filter: &str) -> Vec<String> {
    fn labels(shape: &egui::Shape, result: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => result.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| labels(shape, result)),
            _ => {}
        }
    }

    let mut sections = Sections {
        filter,
        matched: false,
    };
    let mut inputs = WidgetInputs {
        active: None,
        dragging: false,
        focus_text: false,
        named_action: &mut None,
        action_list: &mut None,
    };
    let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
        show(ui, &mut sections, layout, kind, &mut inputs);
    });
    let mut result = Vec::new();
    for shape in &output.shapes {
        labels(&shape.shape, &mut result);
    }
    assert_eq!(sections.matched, result.iter().any(|label| label == TITLE));
    result
}

#[test]
fn layout_search_matches_rows_and_their_aliases() {
    let mut layout = zeph_ui::Layout::default();
    let search = |layout: &mut _, query| search(layout, &Widget::Panel, query);
    let offset = search(&mut layout, "layout anchor offset");
    assert!(offset.iter().any(|label| label == "Anchor offset"));
    assert!(!offset.iter().any(|label| label == "Horizontal anchor"));
    assert!(!offset.iter().any(|label| label == "Gap"));

    let max = search(&mut layout, "maximum width");
    assert!(max.iter().any(|label| label == "Limit max size"));
    assert!(!max.iter().any(|label| label == "Minimum size"));

    let all = search(&mut layout, "layout");
    assert!(all.iter().any(|label| label == "Horizontal anchor"));
    assert!(all.iter().any(|label| label == "Gap"));
}

#[test]
fn layout_search_only_finds_controls_available_to_the_widget() {
    let mut layout = zeph_ui::Layout::default();
    assert!(search(&mut layout, &Widget::Panel, "columns").is_empty());
    assert!(search(&mut layout, &Widget::Panel, "scroll vertically").is_empty());

    layout.flow = Flow::Grid;
    let grid = search(&mut layout, &Widget::Panel, "columns");
    assert!(grid.iter().any(|label| label == "Columns"));
    assert!(!grid.iter().any(|label| label == "Child layout"));

    layout.flow = Flow::Column;
    let scroll = search(&mut layout, &Widget::Panel, "scroll vertically");
    assert!(scroll.iter().any(|label| label == "Scroll vertically"));
    assert!(!scroll.iter().any(|label| label == "Child layout"));
}

#[test]
fn grid_inspector_exposes_axis_spacing_without_overriding_inherited_values() {
    let mut layout = zeph_ui::Layout {
        flow: Flow::Grid,
        gap: 12.0,
        ..Default::default()
    };
    let legacy = layout;
    let fixed = search(&mut layout, &Widget::Panel, "layout");
    for label in [
        "Column sizing",
        "Fixed",
        "Columns",
        "Shared gap",
        "Column gap",
        "Row gap",
    ] {
        assert!(fixed.iter().any(|text| text == label), "{fixed:?}");
    }
    assert!(!fixed.iter().any(|label| label == "Minimum cell width"));
    assert_eq!(layout, legacy);

    layout.min_cell_width = Some(160.0);
    layout.column_gap = Some(20.0);
    let edited = layout;
    let responsive = search(&mut layout, &Widget::Panel, "responsive");
    for label in ["Column sizing", "Responsive", "Minimum cell width"] {
        assert!(
            responsive.iter().any(|text| text == label),
            "{responsive:?}"
        );
    }
    assert!(!responsive.iter().any(|label| label == "Columns"));
    let spacing = search(&mut layout, &Widget::Panel, "grid spacing");
    assert!(spacing.iter().any(|label| label == "Column gap"));
    assert!(spacing.iter().any(|label| label == "Row gap"));
    assert_eq!(
        spacing
            .iter()
            .filter(|label| label.as_str() == "Reset")
            .count(),
        1
    );
    assert_eq!(layout, edited);
}
