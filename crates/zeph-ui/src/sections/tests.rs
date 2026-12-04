use crate::{
    Anchor, Direction, Document, Flow, Intent, Layer, Layout, Node, SCHEMA_VERSION, Ui, Widget,
};

fn scrolling_sections() -> Document {
    let panel = Node {
        id: 1,
        layout: Layout {
            size: Some([320.0, 130.0]),
            flow: Flow::Column,
            scroll_y: true,
            ..Layout::default()
        },
        ..Node::default()
    };
    let section = |id, parent, initially_open| Node {
        id,
        parent: Some(parent),
        kind: Widget::Section { initially_open },
        layout: Layout {
            anchor: [Anchor::Stretch, Anchor::Start],
            flow: Flow::Column,
            gap: 8.0,
            padding: [12.0, 8.0, 12.0, 8.0],
            ..Layout::default()
        },
        ..Node::default()
    };
    let button = |id, parent| Node {
        id,
        parent: Some(parent),
        kind: Widget::Button {
            intent: Intent::Pause,
        },
        layout: Layout {
            size: Some([180.0, 44.0]),
            ..Layout::default()
        },
        ..Node::default()
    };
    Document {
        schema_version: SCHEMA_VERSION,
        reference_resolution: None,
        startup_layer: Layer::Hud,
        layers: Vec::new(),
        text_styles: Default::default(),
        button_appearances: Default::default(),
        nodes: vec![
            panel,
            section(2, 1, false),
            section(3, 2, true),
            button(4, 3),
            button(5, 1),
        ],
    }
}

#[test]
fn nested_sections_reflow_scroll_and_drop_hidden_pointer_captures() {
    let mut ui = Ui::new(scrolling_sections()).unwrap();
    ui.layout([400.0, 300.0], 1.0, [0.0; 4]).unwrap();
    assert_eq!(ui.item(5).unwrap().rect.min[1], 36.0);
    assert_eq!(ui.scroll_panel(1).unwrap().maximum, 0.0);
    assert_eq!(ui.focus(), Some(2));
    ui.activate();
    assert_eq!(ui.section_open(2), Some(true));
    assert_eq!(ui.scroll_panel(1).unwrap().maximum, 62.0);
    ui.navigate(Direction::Down);
    assert_eq!(ui.focus(), Some(3));
    ui.navigate(Direction::Down);
    let point = ui.item(4).unwrap().rect.center();
    ui.pointer_down(1, point);
    assert!(ui.captures(1));
    assert_eq!(ui.focus(), Some(4));
    ui.toggle_section(1);
    assert!(!ui.captures(1));
    assert!(ui.pointer_up(1, point).is_none());
    assert_eq!(ui.focus(), Some(2));
    assert!(ui.navigation_item(3).is_none());
    assert!(ui.navigation_item(4).is_none());
    assert_eq!(ui.scroll_panel(1).unwrap().offset, 0.0);
    assert_eq!(ui.scroll_panel(1).unwrap().maximum, 0.0);
    assert_eq!(ui.item(5).unwrap().rect.min[1], 36.0);
    let header = [200.0, 15.0];
    ui.pointer_down(1, header);
    ui.pointer_up(1, header);
    assert_eq!(ui.section_open(2), Some(true));
    assert!(ui.navigation_item(4).is_some());
}

#[test]
fn authoring_opens_sections_without_changing_the_play_default() {
    let mut ui = Ui::new(scrolling_sections()).unwrap();
    let size = [400.0, 300.0];
    ui.layout_preview(size, 1.0, [0.0; 4], Layer::Hud, true, true)
        .unwrap();
    assert!(ui.item(3).is_some());
    assert_eq!(ui.section_open(2), Some(true));
    ui.layout(size, 1.0, [0.0; 4]).unwrap();
    assert!(ui.item(3).is_none());
    assert_eq!(ui.section_open(2), Some(false));
    ui.activate();
    let header = ui.item(2).unwrap().rect.center();
    ui.pointer_down(1, header);
    ui.pointer_move(1, [header[0], header[1] - 25.0]);
    ui.pointer_up(1, [header[0], header[1] - 25.0]);
    assert_eq!(ui.section_open(2), Some(true));
    assert!(ui.scroll_panel(1).unwrap().offset > 0.0);

    ui.layout_preview(size, 1.0, [0.0; 4], Layer::Hud, false, true)
        .unwrap();
    assert_eq!(ui.section_open(2), Some(false));
    assert!(ui.item(3).is_none());
    ui.set_preview_expanded_sections(true);
    assert!(ui.item(3).is_some());
    ui.layout(size, 1.0, [0.0; 4]).unwrap();
    assert!(ui.item(3).is_some());
}
