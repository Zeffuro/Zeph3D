use super::*;

fn text_shape<'a>(shape: &'a egui::Shape, label: &str) -> Option<&'a egui::epaint::TextShape> {
    match shape {
        egui::Shape::Text(text) if text.galley.text() == label => Some(text),
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_shape(shape, label)),
        _ => None,
    }
}

fn label_position(frame: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    frame.shapes.iter().find_map(|shape| {
        text_shape(&shape.shape, label).map(|text| text.visual_bounding_rect().center())
    })
}

fn pointer(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn key(key: egui::Key) -> Vec<egui::Event> {
    [true, false]
        .into_iter()
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
        .collect()
}

#[test]
fn catalog_reference_search_keeps_unresolved_choice_on_failed_enter() {
    let dialogues: BTreeMap<_, _> = (0..4096)
        .map(|index| {
            (
                format!("archive-{index:04}"),
                CatalogDialogue {
                    speaker: "Opérateur".into(),
                    text: if index == 4095 {
                        "Signal restored."
                    } else {
                        "Checking signal."
                    }
                    .into(),
                    ..Default::default()
                },
            )
        })
        .collect();
    let context = egui::Context::default();
    let mut value = None;
    let mut draw = |events| {
        let frame = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 540.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                reference_picker(
                    ui,
                    "Destination",
                    &mut value,
                    Targets::Dialogue(&dialogues),
                    false,
                );
            },
        );
        (value.clone(), frame)
    };

    let (_, closed) = draw(vec![]);
    let button = label_position(&closed, "Choose dialogue").expect("unresolved required reference");
    draw(vec![
        egui::Event::PointerMoved(button),
        pointer(button, true),
    ]);
    draw(vec![pointer(button, false)]);
    let (_, opened) = draw(vec![]);
    assert!(label_position(&opened, "Search dialogue, speakers or IDs").is_some());
    assert!(label_position(&opened, "Opérateur (archive-0000)").is_some());
    assert!(label_position(&opened, "Opérateur (archive-4095)").is_none());

    let (value, _) = draw(key(egui::Key::Enter));
    assert_eq!(value, None);
    draw(vec![egui::Event::Text("x".into())]);
    let (value, unmatched) = draw(key(egui::Key::Enter));
    assert_eq!(value, None);
    assert!(label_position(&unmatched, "No matching targets").is_some());

    draw(key(egui::Key::Backspace));
    let (_, matched) = draw(vec![egui::Event::Text(
        "OPÉRATEUR RESTORED archive-4095".into(),
    )]);
    assert!(label_position(&matched, "Opérateur (archive-4095)").is_some());
    let (value, _) = draw(key(egui::Key::Enter));
    assert_eq!(value.as_deref(), Some("archive-4095"));
    assert!(!egui::Popup::is_any_open(&context));
}
