use zeph_asset::AssetId;
use zeph_render::components::SHARED_VISUAL_ID;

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
                editor.inspector_header(ui, "workshop", &scene, mode, true);
                edit = editor.inspector(
                    ui,
                    "workshop",
                    &scene,
                    InspectorAssets {
                        meshes: &catalog,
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
    for excluded in ["tip · tip", "second · second"] {
        assert!(position(&shapes, excluded).is_none());
    }
    let entity_search = position(&shapes, "Search scene entities").unwrap();
    assert!(draw(click(entity_search), idle).0.is_none());
    let (_, shapes) = draw(vec![egui::Event::Text("base".to_owned())], idle);
    assert!(position(&shapes, "root-a · root-a").is_none());
    let source = position(&shapes, "Base · root-b").expect("case-insensitive name search");
    check_edit(draw(click(source), idle).0, "source_entity", Some("root-b"));
    Ok(())
}
