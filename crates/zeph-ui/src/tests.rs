use super::*;

fn document(nodes: Vec<Node>) -> Document {
    Document {
        startup_layer: Layer::Hud,
        schema_version: SCHEMA_VERSION,
        reference_resolution: None,
        nodes,
        layers: Vec::new(),
        text_styles: Default::default(),
        button_appearances: Default::default(),
    }
}

fn button(id: WidgetId, parent: Option<WidgetId>, intent: Intent) -> Node {
    Node {
        id,
        parent,
        kind: Widget::Button { intent },
        ..Default::default()
    }
}

fn panel(id: WidgetId, layer: Layer, flow: Flow) -> Node {
    Node {
        id,
        layer: Some(layer),
        layout: Layout {
            flow,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn slider(id: WidgetId, parent: WidgetId) -> Node {
    Node {
        id,
        parent: Some(parent),
        kind: Widget::Slider {
            setting: Setting::MasterVolume,
            min: 0.0,
            max: 1.0,
            step: 0.3,
            value: 0.0,
        },
        ..Default::default()
    }
}

#[test]
fn logical_anchor_offsets_scale_and_keep_linear_sibling_slots() -> anyhow::Result<()> {
    let mut group = panel(1, Layer::Hud, Flow::Row);
    group.layout.size = Some([200.0, 40.0]);
    group.layout.offset = [3.0, -2.0];
    let mut first = button(2, Some(1), Intent::Pause);
    first.layout.size = Some([40.0, 20.0]);
    first.layout.offset = [4.0, 6.0];
    let mut second = button(3, Some(1), Intent::Pause);
    second.layout.size = Some([40.0, 20.0]);
    let source = document(vec![group, first, second]);
    let mut ui = Ui::new(source.clone())?;
    ui.layout([800.0, 600.0], 2.0, [20.0; 4])?;
    assert_eq!(rectangle(&ui, 1).min, [26.0, 16.0]);
    assert_eq!(rectangle(&ui, 2).min, [34.0, 28.0]);
    assert_eq!(rectangle(&ui, 3).min, [106.0, 16.0]);
    let json = serde_json::to_value(&source)?;
    assert_eq!(
        json["nodes"][1]["layout"]["offset"],
        serde_json::json!([4.0, 6.0])
    );
    assert!(json["nodes"][2]["layout"].get("offset").is_none());
    let mut invalid = source;
    invalid.nodes[0].layout.offset[0] = Layout::MAX_OFFSET + 1.0;
    assert!(Ui::new(invalid).is_err());
    Ok(())
}

fn rectangle(ui: &Ui, id: WidgetId) -> Rect {
    ui.items().iter().find(|item| item.id == id).unwrap().rect
}

#[test]
fn nested_modal_preserves_return_focus_and_blocks_lower_layer_input() {
    let mut pause = panel(10, Layer::Pause, Flow::Column);
    pause.layout.anchor = [Anchor::End, Anchor::Center];
    pause.layout.size = Some([208.0, 100.0]);
    let mut settings = panel(20, Layer::Settings, Flow::Column);
    settings.layout.anchor = [Anchor::End, Anchor::End];
    settings.layout.size = Some([208.0, 100.0]);
    let mut confirm = panel(30, Layer::Confirm, Flow::Overlay);
    confirm.layout.anchor = [Anchor::Center; 2];
    confirm.layout.size = Some([208.0, 100.0]);
    let nodes = vec![
        button(1, None, Intent::Pause),
        pause,
        button(11, Some(10), Intent::Resume),
        button(12, Some(10), Intent::OpenSettings),
        settings,
        slider(21, 20),
        button(22, Some(20), Intent::OpenConfirm),
        confirm,
        button(31, Some(30), Intent::CancelConfirm),
    ];
    let mut ui = Ui::new(document(nodes)).unwrap();
    ui.layout([800.0, 600.0], 1.0, [0.0; 4]).unwrap();
    assert_eq!(ui.activate(), Some(Intent::Pause));
    ui.pointer_down(1, [5.0, 5.0]);
    assert!(ui.captures(1));
    ui.set_layer(Layer::Pause);
    assert!(!ui.captures(1));
    assert_eq!(ui.pointer_up(1, [5.0, 5.0]), None);
    assert_eq!(ui.focus(), Some(11));
    ui.navigate(Direction::Down);
    assert_eq!(ui.activate(), Some(Intent::OpenSettings));
    ui.set_layer(Layer::Settings);
    assert_eq!(ui.focus(), Some(21));
    ui.navigate(Direction::Down);
    assert_eq!(ui.focus(), Some(22));
    ui.set_layer(Layer::Confirm);
    assert!(ui.layer_policy().capture_gameplay && ui.layer_policy().pause_simulation);
    assert_eq!(ui.focus(), Some(31));
    assert_eq!(ui.hit_test(rectangle(&ui, 22).center()), None);
    assert_eq!(ui.hit_test(rectangle(&ui, 1).center()), None);
    assert_eq!(ui.activate(), Some(Intent::CancelConfirm));
    ui.set_layer(Layer::Settings);
    assert_eq!(ui.focus(), Some(22));
    ui.set_layer(Layer::Pause);
    assert_eq!(ui.focus(), Some(12));
    ui.set_layer(Layer::Hud);
    assert_eq!(ui.focus(), Some(1));
    assert!(!ui.layer_policy().pause_simulation);
}

#[test]
fn explicit_and_geometric_navigation_survive_hidden_disabled_and_removed_targets() {
    let first = Node {
        navigation: Navigation {
            down: Some(4),
            ..Default::default()
        },
        ..button(2, Some(1), Intent::Pause)
    };
    let mut doc = document(vec![
        panel(1, Layer::Hud, Flow::Column),
        first,
        button(3, Some(1), Intent::Resume),
        button(4, Some(1), Intent::OpenSettings),
    ]);
    doc.layers.push(LayerConfig {
        layer: Layer::Hud,
        focus: Some(2),
        policy: None,
    });
    let mut ui = Ui::new(doc.clone()).unwrap();
    ui.layout([640.0, 480.0], 1.0, [0.0; 4]).unwrap();
    ui.navigate(Direction::Down);
    assert_eq!(ui.focus(), Some(4));
    ui.set_disabled(4, true).unwrap();
    assert_eq!(ui.focus(), Some(2));
    ui.navigate(Direction::Down);
    assert_eq!(ui.focus(), Some(3));
    ui.set_hidden(1, true).unwrap();
    assert!(ui.items().is_empty());
    assert_eq!(ui.activate(), None);
    ui.set_hidden(1, false).unwrap();
    assert_eq!(ui.focus(), Some(2));
    ui.navigate(Direction::Down);
    assert_eq!(ui.focus(), Some(3));
    let mut malformed = doc.clone();
    malformed.nodes.pop();
    assert!(ui.replace_document(malformed).is_err());
    assert_eq!(ui.focus(), Some(3));
    doc.nodes.retain(|node| node.id != 3);
    ui.replace_document(doc).unwrap();
    assert_eq!(ui.focus(), Some(2));
}

#[test]
fn clip_limits_hit_and_invalidation_reuses_geometry_for_paint_changes() {
    let mut parent = panel(1, Layer::Hud, Flow::Overlay);
    parent.layout = Layout {
        size: Some([100.0, 80.0]),
        clip: true,
        ..Default::default()
    };
    let mut child = button(2, Some(1), Intent::Pause);
    child.layout.min_size = [130.0, 32.0];
    let mut ui = Ui::new(document(vec![parent, child])).unwrap();
    ui.layout([400.0, 300.0], 1.0, [10.0, 20.0, 30.0, 40.0])
        .unwrap();
    assert_eq!(rectangle(&ui, 2).min, [10.0, 20.0]);
    assert_eq!(ui.hit_test([109.0, 25.0]), Some(2));
    assert_eq!(ui.hit_test([110.0, 25.0]), None);
    assert_eq!(ui.hit_test([120.0, 25.0]), None);
    let layout_revision = ui.layout_revision();
    let paint_revision = ui.paint_revision();
    ui.layout([400.0, 300.0], 1.0, [10.0, 20.0, 30.0, 40.0])
        .unwrap();
    assert_eq!(ui.layout_revision(), layout_revision);
    assert_eq!(ui.paint_revision(), paint_revision);
    ui.set_text(2, "New text".into()).unwrap();
    assert_eq!(ui.layout_revision(), layout_revision);
    assert_ne!(ui.paint_revision(), paint_revision);
    ui.layout([210.0, 190.0], 1.5, [20.0, 30.0, 20.0, 15.0])
        .unwrap();
    assert_eq!(rectangle(&ui, 2).min, [20.0, 30.0]);
    assert_eq!(ui.hit_test([169.0, 35.0]), Some(2));
    assert_eq!(ui.hit_test([171.0, 35.0]), None);
    assert_ne!(ui.layout_revision(), layout_revision);
    assert!(ui.layout([f32::NAN, 1.0], 1.0, [0.0; 4]).is_err());
    assert_eq!(ui.hit_test([169.0, 35.0]), Some(2));
    ui.layout([0.0, 0.0], 1.0, [20.0; 4]).unwrap();
    assert_eq!(ui.focus(), None);
    assert!(ui.items().is_empty());
}

#[test]
fn simultaneous_touch_owns_two_controls_with_independent_cancel_and_release() {
    let nodes = vec![
        panel(1, Layer::Hud, Flow::Column),
        slider(2, 1),
        button(3, Some(1), Intent::Pause),
    ];
    let mut ui = Ui::new(document(nodes)).unwrap();
    ui.layout([640.0, 480.0], 1.0, [0.0; 4]).unwrap();
    let slider_point = rectangle(&ui, 2).center();
    let button_point = rectangle(&ui, 3).center();
    ui.pointer_hover(Some(slider_point));
    assert_eq!(
        ui.pointer_down(10, slider_point),
        Some(Intent::SetSetting {
            setting: Setting::MasterVolume,
            value: 0.6
        })
    );
    assert_eq!(ui.pointer_down(11, button_point), None);
    assert_eq!(ui.pointer_down(12, button_point), None);
    assert!(ui.captures(10) && ui.captures(11) && !ui.captures(12));
    assert_eq!(ui.hover(), Some(2));
    assert_eq!(ui.focus(), Some(3));
    assert_eq!(
        ui.pointer_move(10, [300.0, button_point[1]]),
        Some(Intent::SetSetting {
            setting: Setting::MasterVolume,
            value: 1.0
        })
    );
    assert_eq!(ui.pointer_up(11, button_point), Some(Intent::Pause));
    ui.pointer_cancel(10);
    assert!(!ui.captures(10));
    assert_eq!(ui.pointer_up(10, slider_point), None);
    ui.navigate(Direction::Up);
    assert_eq!(
        ui.navigate(Direction::Left),
        Some(Intent::SetSetting {
            setting: Setting::MasterVolume,
            value: 0.90000004
        })
    );
    ui.pointer_down(10, slider_point);
    ui.set_hidden(1, true).unwrap();
    assert!(!ui.captures(10));
    assert_eq!(ui.hover(), None);
    assert_eq!(ui.pointer_up(10, slider_point), None);
}

#[test]
fn grid_compacts_hidden_children_and_places_anchors_with_safe_area() {
    let mut grid = panel(1, Layer::Hud, Flow::Grid);
    grid.layout = Layout {
        flow: Flow::Grid,
        columns: 2,
        anchor: [Anchor::End, Anchor::Center],
        size: Some([210.0, 110.0]),
        padding: [5.0; 4],
        gap: 10.0,
        ..Default::default()
    };
    let mut last = button(4, Some(1), Intent::Pause);
    last.layout.size = Some([40.0, 20.0]);
    last.layout.anchor = [Anchor::End, Anchor::End];
    let nodes = vec![
        grid,
        button(2, Some(1), Intent::Pause),
        Node {
            hidden: true,
            ..button(3, Some(1), Intent::Pause)
        },
        last,
    ];
    let mut ui = Ui::new(document(nodes)).unwrap();
    ui.layout([400.0, 300.0], 1.0, [20.0; 4]).unwrap();
    assert_eq!(
        rectangle(&ui, 1),
        Rect {
            min: [170.0, 95.0],
            max: [380.0, 205.0]
        }
    );
    assert_eq!(
        rectangle(&ui, 4),
        Rect {
            min: [335.0, 180.0],
            max: [375.0, 200.0]
        }
    );
}

#[test]
fn serialization_round_trip_enforces_version_bounds_and_references() {
    let valid = br#"{
        "schema_version": 1,
        "nodes": [
            {"id": 2, "parent": 1, "kind": {"type": "button", "intent": "resume"}},
            {"id": 1, "layer": "pause", "layout": {"flow": "column", "anchor": ["center", "end"]}}
        ],
        "layers": [{"layer": "pause", "focus": 2}]
    }"#;
    let doc = Document::from_json(valid).unwrap();
    assert_eq!(
        Document::from_json(&serde_json::to_vec(&doc).unwrap()).unwrap(),
        doc
    );
    let mut invalid = doc.clone();
    invalid.schema_version = SCHEMA_VERSION + 1;
    assert!(invalid.validate().is_err());
    invalid = doc.clone();
    invalid.nodes.push(invalid.nodes[0].clone());
    assert!(invalid.validate().is_err());
    invalid = doc.clone();
    invalid.nodes[0].text = "Résumé".into();
    assert!(invalid.validate().is_err());
    invalid = doc.clone();
    invalid.nodes[0].layer = Some(Layer::Hud);
    assert!(invalid.validate().is_err());
    invalid = doc.clone();
    invalid.nodes[1].parent = Some(1);
    assert!(invalid.validate().is_err());
    invalid = doc.clone();
    invalid.nodes[1].layout.padding[0] = f32::NAN;
    assert!(invalid.validate().is_err());
    invalid = doc.clone();
    invalid.nodes[0].navigation.down = Some(99);
    assert!(invalid.validate().is_err());
    assert!(Document::from_json(&vec![b' '; MAX_DOCUMENT_BYTES + 1]).is_err());
}
