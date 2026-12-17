use egui::accesskit::{NodeId, Role, Toggled};
use zeph_render::Entity;

use super::*;

const FIRST: &str = "Prüfreihe 00000 für die bewegliche Plattform im unteren Werkstattbereich";
const SECOND: &str = "Prüfreihe 00001 für die bewegliche Plattform im unteren Werkstattbereich";

fn numbered_scene() -> EntityScene {
    EntityScene::new(
        [
            ("scale-group", "Prüfobjekt Group"),
            ("scale-fill-0", FIRST),
            ("scale-fill-1", SECOND),
        ]
        .map(|(id, name)| Entity {
            id: id.into(),
            name: name.into(),
            parent: None,
            transform: Default::default(),
            visual: None,
            components: Default::default(),
        })
        .into(),
    )
}

fn result(frame: &egui::FullOutput, name: &str, selected: Toggled) -> NodeId {
    let update = frame.platform_output.accesskit_update.as_ref().unwrap();
    let label = format!("{name}, Group");
    let mut matching = update
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(&label));
    let (id, node) = matching.next().expect("full result name");
    assert_eq!(node.toggled(), Some(selected));
    assert!(matching.next().is_none());
    *id
}

fn caption(frame: &egui::FullOutput, digits: &str) -> egui::Pos2 {
    frame
        .shapes
        .iter()
        .find_map(|shape| {
            let egui::Shape::Text(text) = &shape.shape else {
                return None;
            };
            let painted = text.galley.rows.first()?.text();
            if !painted.contains('…') || !painted.ends_with(digits) {
                return None;
            }
            assert!(painted.starts_with('P'), "{painted}");
            assert!(!text.galley.elided);
            assert_eq!(text.galley.rows.len(), 1);
            let bounds = text.visual_bounding_rect();
            assert!(shape.clip_rect.contains_rect(bounds), "{painted}");
            Some(bounds.center())
        })
        .unwrap_or_else(|| panic!("missing visible number {digits}"))
}

#[test]
fn compact_entity_search_preserves_numbers_focus_and_result_identity() {
    let scene = numbered_scene();
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let mut gui = Harness {
            pane_size: Some(egui::vec2(310.0, 320.0)),
            ..Default::default()
        };
        gui.context.enable_accesskit();
        gui.context.set_pixels_per_point(scale);
        let (_, initial) = gui.draw(&scene, vec![]);
        gui.click(&scene, location(&initial, "Filter entities"));
        let (_, wide) = gui.draw(&scene, vec![egui::Event::Text("Prüfreihe 0000".into())]);
        let first = result(&wide, FIRST, Toggled::False);
        let second = result(&wide, SECOND, Toggled::False);
        assert_ne!(first, second);
        for name in [FIRST, SECOND] {
            assert!(wide.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(t) if t.galley.text() == name
                    && t.galley.rows[0].text().starts_with(name.split_once(" für").unwrap().0)
            )));
        }

        gui.pane_size = Some(egui::vec2(155.0, 320.0));
        let (_, both) = gui.draw(&scene, vec![]);
        assert!(caption(&both, "00000").y < caption(&both, "00001").y);
        assert_eq!(result(&both, FIRST, Toggled::False), first);
        assert_eq!(result(&both, SECOND, Toggled::False), second);
        for (digit, id, name) in [("0", first, FIRST), ("1", second, SECOND)] {
            let (_, frame) = gui.draw(&scene, vec![egui::Event::Text(digit.into())]);
            assert_eq!(gui.browser.tree.rows().len(), 1);
            assert_eq!(
                *gui.browser.tree.filter_mut(),
                format!("Prüfreihe 0000{digit}")
            );
            assert_eq!(gui.browser.selected(), Some("scale-group"));
            assert_eq!(result(&frame, name, Toggled::False), id);
            let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
            assert!(tree.nodes.iter().any(|(node_id, node)| {
                *node_id == tree.focus && node.label() == Some("Filter entities")
            }));
            let point = caption(&frame, &format!("0000{digit}"));
            if digit == "0" {
                gui.draw(&scene, vec![key(egui::Key::Backspace)]);
            } else {
                assert!(gui.click(&scene, point).is_none());
                assert_eq!(gui.browser.selected(), Some("scale-fill-1"));
                let (_, active) = gui.draw(&scene, vec![]);
                assert_eq!(result(&active, name, Toggled::True), second);
            }
        }
    }
}

#[test]
fn narrow_results_keep_a_visible_number_before_a_shared_numeric_suffix() {
    let mut scene = numbered_scene();
    scene.entities[1].name = "A1 Long description 000000000000".into();
    scene.entities[2].name = "A2 Long description 000000000000".into();
    let mut gui = Harness::default();
    gui.browser.refresh(SCENE, Some(&scene), None);
    gui.browser.tree.filter_mut().push('A');
    gui.browser.tree.rebuild_rows();
    gui.pane_size = Some(egui::vec2(64.0, 120.0));
    let (_, frame) = gui.draw(&scene, vec![]);
    for prefix in ["A1", "A2"] {
        assert!(frame.shapes.iter().any(|s| matches!(&s.shape,
            egui::Shape::Text(t) if t.galley.rows[0].text().starts_with(prefix)
                && s.clip_rect.contains_rect(t.visual_bounding_rect())
        )));
    }
}

#[test]
fn narrow_entity_search_keeps_the_last_digits_and_separate_ids_for_equal_names() {
    let mut scene = numbered_scene();
    scene.entities[1].name = "Platform 12345".into();
    scene.entities[2].name = "Platform 12345".into();
    let mut gui = Harness::default();
    gui.context.enable_accesskit();
    gui.browser.refresh(SCENE, Some(&scene), None);
    gui.browser.tree.filter_mut().push_str("scale-fill");
    gui.browser.tree.rebuild_rows();
    for (width, suffix) in [(64.0, "12345"), (49.0, "5"), (40.0, "5")] {
        gui.pane_size = Some(egui::vec2(width, 120.0));
        let (_, frame) = gui.draw(&scene, vec![]);
        let mut ids = frame
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .filter_map(|(id, node)| {
                (node.label() == Some("Platform 12345, Group")).then_some(*id)
            });
        assert_ne!(ids.next().unwrap(), ids.next().unwrap());
        assert!(ids.next().is_none());
        let painted = frame
            .shapes
            .iter()
            .filter_map(|shape| {
                let egui::Shape::Text(text) = &shape.shape else {
                    return None;
                };
                let label = text.galley.rows.first()?.text();
                if !label.ends_with(suffix) {
                    return None;
                }
                assert!(!text.galley.elided);
                assert!(shape.clip_rect.contains_rect(text.visual_bounding_rect()));
                Some(label)
            })
            .collect::<Vec<_>>();
        assert_eq!(painted.len(), 2, "{width} points showed {painted:?}");
    }
}
