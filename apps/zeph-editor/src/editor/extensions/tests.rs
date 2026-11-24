use super::*;

#[test]
fn registered_offset_widget_applies_atomic_edits_and_disappears_on_disable() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Widget test","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"a","name":"A","components":[{"type":"zeph/visual-offset","version":1,"fields":{"x":1}}]},
                {"id":"b","name":"B","components":[{"type":"zeph/visual-offset","version":1,"fields":{"enabled":false,"y":2,"z":3}}]}
            ]}}]
    }"#;
    let root = tempfile::tempdir()?;
    let session = EditSession::read_manifest(&manifest[..])?;
    let mut editor = Editor::from_session(session, root.path(), None);
    let scene = scene_entities(&editor.session, "workshop").expect("fixture scene");
    assert!(
        editor
            .entities
            .select_entity("workshop", scene, Some("a"), false)
    );
    assert!(
        editor
            .entities
            .select_entity("workshop", scene, Some("b"), true)
    );
    let initial = editor.session.manifest_json()?;

    let context = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        context
            .run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(440.0, 1000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| editor.inspector(ui),
            )
            .shapes
    };
    fn label(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(entry) if entry.galley.text() == text => {
                Some(entry.visual_bounding_rect().center())
            }
            egui::Shape::Vec(children) => children.iter().find_map(|child| label(child, text)),
            _ => None,
        }
    }
    let position = |shapes: &[egui::epaint::ClippedShape], text| {
        shapes.iter().find_map(|shape| label(&shape.shape, text))
    };
    let click = |pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    };

    let match_xyz = position(&draw(&mut editor, Vec::new()), "Match active XYZ")
        .expect("registered match tool");
    editor.session.begin_transaction()?;
    draw(&mut editor, click(match_xyz));
    editor.session.cancel_transaction()?;
    assert_eq!(editor.session.manifest_json()?, initial);
    assert!(!editor.session.can_undo());

    let match_xyz = position(&draw(&mut editor, Vec::new()), "Match active XYZ").unwrap();
    draw(&mut editor, click(match_xyz));
    let matched = editor.session.manifest_json()?;
    let scene = scene_entities(&editor.session, "workshop").unwrap();
    assert_eq!(
        scene.entities[0].components.visual_offset(),
        [0.0, 2.0, 3.0]
    );
    assert_eq!(scene.entities[1].components.visual_offset(), [0.0; 3]);
    assert_eq!(
        scene.entities[1]
            .components
            .get("zeph/visual-offset")
            .unwrap()
            .fields()["enabled"],
        false
    );

    let reset_xyz = position(&draw(&mut editor, Vec::new()), "Reset XYZ").unwrap();
    draw(&mut editor, click(reset_xyz));
    let scene = scene_entities(&editor.session, "workshop").unwrap();
    assert!(
        scene.entities[0]
            .components
            .get("zeph/visual-offset")
            .unwrap()
            .fields()
            .is_empty()
    );
    assert_eq!(
        scene.entities[1]
            .components
            .get("zeph/visual-offset")
            .unwrap()
            .fields()
            .len(),
        1
    );
    editor.invoke_action("undo", None)?;
    assert_eq!(editor.session.manifest_json()?, matched);
    editor.invoke_action("undo", None)?;
    assert_eq!(editor.session.manifest_json()?, initial);
    assert!(!editor.session.can_undo());

    editor.set_extension_enabled("showcase-tools", false)?;
    let shapes = draw(&mut editor, Vec::new());
    assert!(position(&shapes, "Reset XYZ").is_none());
    assert!(position(&shapes, "Match active XYZ").is_none());
    assert!(position(&shapes, "Visual Offset").is_some());
    assert_eq!(editor.session.manifest_json()?, initial);
    Ok(())
}

#[test]
fn marker_size_renders_in_the_inspector_only_while_registered() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[]}}]
    }"#;
    let root = tempfile::tempdir()?;
    let session = EditSession::read_manifest(&manifest[..])?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.invoke_action("showcase-tools/insert-marker", None)?;

    fn marker_size(shape: &egui::Shape) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text() == "Marker size",
            egui::Shape::Vec(children) => children.iter().any(marker_size),
            _ => false,
        }
    }

    let context = egui::Context::default();
    let output = context.run_ui(egui::RawInput::default(), |ui| editor.inspector(ui));
    assert!(output.shapes.iter().any(|entry| marker_size(&entry.shape)));
    let output = context.run_ui(egui::RawInput::default(), |ui| editor.hierarchy(ui));
    assert!(!output.shapes.iter().any(|entry| marker_size(&entry.shape)));

    editor.set_extension_enabled("showcase-tools", false)?;
    let output = context.run_ui(egui::RawInput::default(), |ui| editor.inspector(ui));
    assert!(!output.shapes.iter().any(|entry| marker_size(&entry.shape)));
    assert_eq!(editor.entities.selected(), Some("showcase-marker-1"));
    Ok(())
}
