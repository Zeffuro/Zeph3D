use super::*;

#[test]
fn viewport_scene_tabs_distinguish_duplicate_titles() -> Result<()> {
    let root = tempfile::tempdir()?;
    let session = EditSession::read_manifest(
        br#"{
            "version":1,"title":"Project","default_scene":"north",
            "scenes":[
                {"id":"north","title":"Signal Crossing","background":[0,0,0],"geometry":{"type":"triangle"}},
                {"id":"south","title":"Signal Crossing","background":[0,0,0],"geometry":{"type":"triangle"}}
            ]
        }"#
        .as_slice(),
    )?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.activate_scene_tab("south".into())?;
    let revision = editor.session.revision();

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let draw = |editor: &mut Editor, width, events| {
        ctx.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 300.0),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.scene_tab_bar(ui),
        )
    };
    let wide = draw(&mut editor, 650.0, Vec::new());
    let compact_width = 152.0;
    let compact = draw(&mut editor, compact_width, Vec::new());
    let north = "Signal Crossing (north)";
    let south = "Signal Crossing (south)";
    for (id, caption) in [("north", north), ("south", south)] {
        assert!(text_center(&wide, caption).is_some());
        assert!(text_center(&compact, id).is_some());
        assert_eq!(
            accessible_id(&wide, caption),
            accessible_id(&compact, caption)
        );
        let close = format!("Close {caption}");
        assert_eq!(
            accessible_id(&wide, &close),
            accessible_id(&compact, &close)
        );
    }
    assert_ne!(
        accessible_id(&compact, north),
        accessible_id(&compact, south)
    );

    let pos = text_center(&compact, "north").expect("north tab is visible");
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    draw(
        &mut editor,
        compact_width,
        vec![egui::Event::PointerMoved(pos), click(true)],
    );
    draw(&mut editor, compact_width, vec![click(false)]);
    assert_eq!(editor.selected, "north");
    assert_eq!(editor.open_scene_tabs(), ["north", "south"]);

    editor.move_scene_tab("south", 0)?;
    let reordered = draw(&mut editor, 650.0, Vec::new());
    assert!(text_center(&reordered, south).unwrap().x < text_center(&reordered, north).unwrap().x);
    assert_eq!(
        accessible_id(&wide, north),
        accessible_id(&reordered, north)
    );
    assert_eq!(
        accessible_id(&wide, south),
        accessible_id(&reordered, south)
    );
    assert_eq!(editor.selected, "north");
    assert_eq!(editor.session.revision(), revision);
    assert!(!editor.session.can_undo());

    editor.apply_edit(EditCommand::SetSceneTitle {
        scene: "south".into(),
        title: "Signal Station".into(),
    })?;
    let renamed = draw(&mut editor, 650.0, Vec::new());
    for (before, after) in [(north, "Signal Crossing"), (south, "Signal Station")] {
        assert!(text_center(&renamed, after).is_some());
        assert_eq!(accessible_id(&wide, before), accessible_id(&renamed, after));
    }
    editor.apply_edit(EditCommand::Undo {})?;
    let undone = draw(&mut editor, 650.0, Vec::new());
    assert_eq!(accessible_id(&wide, north), accessible_id(&undone, north));
    assert_eq!(accessible_id(&wide, south), accessible_id(&undone, south));
    assert_eq!(editor.open_scene_tabs(), ["south", "north"]);
    assert_eq!(editor.selected, "north");
    Ok(())
}

fn text_center(output: &egui::FullOutput, caption: &str) -> Option<egui::Pos2> {
    fn find(shape: &egui::Shape, caption: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == caption && !text.galley.elided => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, caption)),
            _ => None,
        }
    }

    output
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape, caption).filter(|pos| shape.clip_rect.contains(*pos)))
}

fn accessible_id(output: &egui::FullOutput, caption: &str) -> egui::accesskit::NodeId {
    output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find_map(|(id, node)| (node.label() == Some(caption)).then_some(*id))
        .unwrap_or_else(|| panic!("Missing accessible caption {caption}"))
}
