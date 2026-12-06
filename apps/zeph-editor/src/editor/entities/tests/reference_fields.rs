use zeph_asset::AssetId;
use zeph_render::components::{LUAU_SCRIPT_ID, SHARED_VISUAL_ID, WASM_SCRIPT_ID};

use super::*;

#[test]
fn component_reference_pickers_filter_targets_and_issue_typed_edits() -> anyhow::Result<()> {
    let mut scene = scene();
    scene.entities[1].name = "Base".to_owned();
    scene.entities[0].components = serde_json::from_value(serde_json::json!([
        {"type": SHARED_VISUAL_ID, "version": 1, "fields": {"mesh": "mesh/old"}}
    ]))?;
    scene.entities[3]
        .components
        .set_present(SHARED_VISUAL_ID, true)?;
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), Some("tip"));
    assert!(editor.select_entity("workshop", &scene, Some("second"), true));
    let catalog = ["project/legacy-mesh", "mesh/new", "mesh/other"]
        .into_iter()
        .map(AssetId::parse)
        .collect::<anyhow::Result<_>>()?;
    let context = egui::Context::default();
    let mut draw = |events, mode| {
        let mut edit = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 1000.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.inspector_header(ui, "workshop", &scene, mode, true, None);
                edit = editor.inspector(
                    ui,
                    "workshop",
                    &scene,
                    InspectorAssets {
                        project: None,
                        project_root: None,
                        meshes: &catalog,
                        textures: None,
                        previews: None,
                        scripts: None,
                        plugins: None,
                        script_details: None,
                        materials: &Default::default(),
                        animation: None,
                        extensions: None,
                    },
                    mode,
                );
            },
        );
        (edit, output.shapes)
    };
    let idle = InspectorMode::Idle;
    let preview = InspectorMode::ExternalPreview;
    let position = |shapes: &[egui::epaint::ClippedShape], label| {
        shapes
            .iter()
            .find_map(|shape| text_position(&shape.shape, label))
    };
    let click = |pos| {
        let event = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), event(true), event(false)]
    };
    let check_edit = |edit, field: &str, id: Option<&str>| {
        let Some(InspectorEdit::Apply(EditCommand::SetEntityProperty {
            scene,
            entities,
            property:
                EntityPropertyEdit::Component {
                    component,
                    property,
                    value,
                },
        })) = edit
        else {
            panic!("expected a typed component field edit for {field}");
        };
        assert_eq!(scene, "workshop");
        assert_eq!(entities, ["tip", "second"]);
        assert_eq!(component, SHARED_VISUAL_ID);
        assert_eq!(property, field);
        assert_eq!(value, id.map(|id| ComponentValue::Reference(id.to_owned())));
    };

    let (_, shapes) = draw(vec![], idle);
    let filter = position(&shapes, "Search properties").unwrap();
    assert!(draw(click(filter), idle).0.is_none());
    let (_, shapes) = draw(vec![egui::Event::Text("shared visual".to_owned())], idle);
    let mesh = position(&shapes, "Mixed values").expect("mixed mesh field");
    let entity = position(&shapes, "Unset").expect("unset entity field");
    let default = position(&shapes, "Default").expect("mesh default");

    for mode in [preview, InspectorMode::DragPreview] {
        let (edit, shapes) = draw(click(mesh), mode);
        assert!(edit.is_none());
        assert!(position(&shapes, "Search cooked meshes").is_none());
        assert!(draw(click(default), mode).0.is_none());
    }
    assert!(draw(vec![], idle).0.is_none());
    assert!(draw(click(mesh), idle).0.is_none());
    let (_, shapes) = draw(vec![], idle);
    assert!(position(&shapes, "project/legacy-mesh").is_none());
    let new_mesh = position(&shapes, "mesh/new").expect("matching mesh namespace");
    check_edit(
        draw(click(new_mesh), idle).0,
        "mesh_asset",
        Some("mesh/new"),
    );
    check_edit(draw(click(default), idle).0, "mesh_asset", None);

    assert!(draw(click(entity), idle).0.is_none());
    let (_, shapes) = draw(vec![], idle);
    for excluded in ["tip (tip)", "second (second)"] {
        assert!(position(&shapes, excluded).is_none());
    }
    let entity_search = position(&shapes, "Search scene entities").unwrap();
    assert!(draw(click(entity_search), idle).0.is_none());
    let (_, shapes) = draw(vec![egui::Event::Text("base".to_owned())], idle);
    assert!(position(&shapes, "root-a (root-a)").is_none());
    let source = position(&shapes, "Base (root-b)").expect("case-insensitive name search");
    check_edit(draw(click(source), idle).0, "source_entity", Some("root-b"));
    Ok(())
}

#[test]
fn luau_script_inspector_picks_a_stable_id_and_requests_creation() -> anyhow::Result<()> {
    let mut scene = scene();
    scene.entities[0]
        .components
        .set_present(LUAU_SCRIPT_ID, true)?;
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), Some("tip"));
    let id = AssetId::parse("script/starter")?;
    let scripts = [id.clone()].into();
    let context = egui::Context::default();
    let width = std::cell::Cell::new(480.0);
    let mut draw = |scene: &EntityScene, events| {
        let mut edit = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width.get(), 1000.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                edit = editor.inspector(
                    ui,
                    "workshop",
                    scene,
                    InspectorAssets {
                        project: None,
                        project_root: Some(std::path::Path::new(".")),
                        meshes: &Default::default(),
                        textures: None,
                        previews: None,
                        scripts: Some(&scripts),
                        plugins: None,
                        script_details: None,
                        materials: &Default::default(),
                        animation: None,
                        extensions: None,
                    },
                    InspectorMode::Idle,
                );
            },
        );
        (edit, output.shapes)
    };
    let click = |shapes: &[egui::epaint::ClippedShape], label| {
        let pos = shapes
            .iter()
            .find_map(|shape| text_position(&shape.shape, label))
            .expect(label);
        pointer_click(pos)
    };

    let (_, shapes) = draw(&scene, vec![]);
    draw(&scene, click(&shapes, "Unset"));
    let (_, shapes) = draw(&scene, vec![]);
    let (pick, _) = draw(&scene, click(&shapes, id.as_str()));
    assert!(matches!(
        pick,
        Some(InspectorEdit::Apply(EditCommand::SetEntityProperty {
            entities,
            property: EntityPropertyEdit::Component {
                component, property, value: Some(ComponentValue::Reference(source)),
            },
            ..
        })) if entities == ["tip"]
            && component == LUAU_SCRIPT_ID
            && property == "source"
            && source == id.as_str()
    ));

    let (_, shapes) = draw(&scene, vec![]);
    draw(&scene, click(&shapes, "Create Script…"));
    let (_, shapes) = draw(&scene, vec![egui::Event::Text("new-motion".to_owned())]);
    let (create, _) = draw(&scene, click(&shapes, "Create & Attach"));
    assert!(matches!(create, Some(InspectorEdit::CreateScript { name }) if name == "new-motion"));

    scene.entities[0].components = serde_json::from_value(serde_json::json!([
        {"type": LUAU_SCRIPT_ID, "version": 1, "fields": {"source": id.as_str()}}
    ]))?;
    for pane in [480.0, 190.0] {
        width.set(pane);
        let (_, shapes) = draw(&scene, vec![]);
        let source = shapes
            .iter()
            .find_map(|shape| text_position(&shape.shape, id.as_str()))
            .expect("script asset");
        let pencil = script_icon_position(&shapes, true);
        assert!(pencil.x > source.x && (pencil.y - source.y).abs() <= 4.0);
        let (edit, _) = draw(&scene, pointer_click(pencil));
        assert!(matches!(edit, Some(InspectorEdit::EditScript(source)) if source == id));
    }
    width.set(480.0);
    let (_, shapes) = draw(&scene, vec![]);
    draw(&scene, pointer_click(script_icon_position(&shapes, false)));
    let (_, shapes) = draw(&scene, vec![]);
    let (open, _) = draw(&scene, click(&shapes, "Open Script"));
    assert!(matches!(open, Some(InspectorEdit::OpenScript(source)) if source == id));

    let (_, shapes) = draw(&scene, vec![]);
    draw(&scene, pointer_click(script_icon_position(&shapes, false)));
    let (_, shapes) = draw(&scene, vec![]);
    draw(&scene, click(&shapes, "Create Script…"));
    let (_, shapes) = draw(&scene, vec![egui::Event::Text("second-motion".to_owned())]);
    let (create, _) = draw(&scene, click(&shapes, "Create & Attach"));
    assert!(
        matches!(create, Some(InspectorEdit::CreateScript { name }) if name == "second-motion")
    );

    let mut draw_header = |events| {
        let mut edit = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 1000.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                (_, edit) = editor.inspector_header(
                    ui,
                    "workshop",
                    &scene,
                    InspectorMode::Idle,
                    true,
                    None,
                );
            },
        );
        (edit, output.shapes)
    };
    let (_, shapes) = draw_header(vec![]);
    draw_header(click(&shapes, "Remove Component"));
    let (_, shapes) = draw_header(vec![]);
    let (remove, _) = draw_header(click(&shapes, "Luau Script"));
    assert!(matches!(remove, Some(EditCommand::SetEntityProperty {
        entities,
        property: EntityPropertyEdit::ComponentPresence { component, present: false },
        ..
    }) if entities == ["tip"] && component == LUAU_SCRIPT_ID));
    Ok(())
}

fn pointer_click(pos: egui::Pos2) -> Vec<egui::Event> {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![egui::Event::PointerMoved(pos), button(true), button(false)]
}

fn script_icon_position(shapes: &[egui::epaint::ClippedShape], pencil: bool) -> egui::Pos2 {
    fn find(shape: &egui::Shape, pencil: bool) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Circle(circle) if !pencil && (circle.radius - 1.15).abs() < 0.01 => {
                Some(circle.center + egui::vec2(4.0, 0.0))
            }
            egui::Shape::Path(path)
                if pencil
                    && path.closed
                    && path.points.len() == 5
                    && (path.points[1] - path.points[0] - egui::vec2(1.0, -3.5)).length()
                        < 0.01 =>
            {
                Some(path.points[0] + egui::vec2(5.0, -5.0))
            }
            egui::Shape::Vec(children) => children.iter().find_map(|child| find(child, pencil)),
            _ => None,
        }
    }
    shapes
        .iter()
        .find_map(|shape| find(&shape.shape, pencil))
        .expect("script icon")
}

#[test]
fn component_actions_stack_at_narrow_inspector_widths() {
    fn caption<'a>(shape: &'a egui::Shape, label: &str) -> Option<&'a egui::epaint::TextShape> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => Some(text),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| caption(shape, label)),
            _ => None,
        }
    }

    let scene = scene();
    for (width, stacked, action_lines) in [
        (96.0, true, 2),
        (200.0, true, 1),
        (260.0, false, 1),
        (400.0, false, 1),
    ] {
        let context = egui::Context::default();
        let mut editor = EntityEditor::default();
        editor.refresh("workshop", Some(&scene), Some("tip"));
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 420.0),
                )),
                ..Default::default()
            },
            |ui| {
                editor.inspector_header(ui, "workshop", &scene, InspectorMode::Idle, true, None);
            },
        );
        let bounds = |label, lines| {
            let (text, clip) = output
                .shapes
                .iter()
                .find_map(|shape| caption(&shape.shape, label).map(|text| (text, shape.clip_rect)))
                .unwrap_or_else(|| panic!("Missing {label} at {width} points"));
            let bounds = text.visual_bounding_rect();
            assert_eq!(text.galley.rows.len(), lines, "{label} at {width} points");
            assert!(clip.expand(1.0).contains_rect(bounds), "{label} is clipped");
            bounds
        };
        let add = bounds("Add Component", action_lines);
        let remove = bounds("Remove Component", action_lines);
        if action_lines == 1 {
            let search = bounds("Search properties", 1);
            assert!(add.top() >= search.top() - 2.0 && add.top() <= search.top() + 30.0);
        }
        if stacked {
            assert!((remove.left() - add.left()).abs() <= 2.0 && remove.top() > add.bottom());
        } else {
            assert!(remove.left() > add.right() && (remove.top() - add.top()).abs() <= 2.0);
        }
    }
}

#[test]
fn add_component_picker_blocks_a_second_active_script_driver() -> anyhow::Result<()> {
    let mut scene = scene();
    scene.entities[0]
        .components
        .set_present(LUAU_SCRIPT_ID, true)?;
    scene.entities[0].components.set_field(
        LUAU_SCRIPT_ID,
        "source",
        Some(ComponentValue::Reference("script/starter".into())),
    )?;
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), Some("tip"));
    let context = egui::Context::default();
    let mut draw = |scene: &EntityScene, events| {
        let mut edit = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 620.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                edit = editor
                    .inspector_header(ui, "workshop", scene, InspectorMode::Idle, true, None)
                    .1;
            },
        );
        (edit, output)
    };
    let position = |output: &egui::FullOutput, label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| text_position(&shape.shape, label))
    };
    let (_, header) = draw(&scene, vec![]);
    let add = position(&header, "Add Component").unwrap();
    draw(&scene, pointer_click(add));
    let (_, options) = draw(&scene, vec![egui::Event::Text("rust script".into())]);
    let rust = position(&options, "Rust Script").expect("disabled Rust Script choice");
    let enter = egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    assert!(draw(&scene, vec![enter]).0.is_none());
    assert!(draw(&scene, pointer_click(rust)).0.is_none());

    scene.entities[0].components.set_field(
        LUAU_SCRIPT_ID,
        "enabled",
        Some(ComponentValue::Bool(false)),
    )?;
    let (_, options) = draw(&scene, vec![]);
    let rust = position(&options, "Rust Script").unwrap();
    let (add, _) = draw(&scene, pointer_click(rust));
    assert!(matches!(add, Some(EditCommand::SetEntityProperty {
        property: EntityPropertyEdit::ComponentPresence { component, present: true },
        entities,
        ..
    }) if component == WASM_SCRIPT_ID && entities == ["tip"]));
    Ok(())
}
