use eframe::egui;
use zeph_render::components::{ComponentValue, VISUAL_OFFSET_ID};
use zeph_render::editing::{
    EditCommand, EditSession, EntityAxis, EntityPropertyEdit, EntityTransformField,
};
use zeph_render::{Entity, EntityScene, EntityTransform};

use super::{
    DragUpdate, EntityEditor, HierarchyAction, InspectorAssets, InspectorEdit, InspectorMode,
};

mod reference_fields;
mod skinned_visual;

fn entity(id: &str, parent: Option<&str>) -> Entity {
    Entity {
        id: id.into(),
        name: id.into(),
        parent: parent.map(str::to_owned),
        transform: EntityTransform::default(),
        visual: None,
        components: Default::default(),
    }
}

fn scene() -> EntityScene {
    EntityScene::new(vec![
        entity("tip", Some("first")),
        entity("root-b", None),
        entity("root-a", None),
        entity("second", Some("root-a")),
        entity("first", Some("root-a")),
    ])
}

fn text_position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
    match shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            Some(text.visual_bounding_rect().center())
        }
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_position(shape, label)),
        _ => None,
    }
}

#[test]
fn component_inspector_previews_drags_and_validates_numeric_edits() -> anyhow::Result<()> {
    let mut scene = scene();
    for (index, value) in [(0, 1.0), (3, 2.0)] {
        let components = &mut scene.entities[index].components;
        components.set_present(VISUAL_OFFSET_ID, true)?;
        components.set_field(VISUAL_OFFSET_ID, "x", Some(ComponentValue::Number(value)))?;
    }
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), Some("tip"));
    assert!(editor.select_entity("workshop", &scene, Some("second"), true));
    assert!(editor.selected_ids().eq(["tip", "second"]));
    let context = egui::Context::default();
    let mut draw = |events| {
        let mut command = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 1000.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                command = editor.inspector(
                    ui,
                    "workshop",
                    &scene,
                    InspectorAssets {
                        project: None,
                        project_root: None,
                        meshes: &Default::default(),
                        textures: None,
                        previews: None,
                        scripts: None,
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
        (command, output.shapes)
    };
    let (_, shapes) = draw(vec![]);
    let origin = shapes
        .iter()
        .find_map(|shape| text_position(&shape.shape, "—"))
        .expect("mixed component X");
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let pointer_down = || vec![egui::Event::PointerMoved(origin), button(origin, true)];
    assert!(draw(pointer_down()).0.is_none());
    let first = origin + egui::vec2(10.0, 0.0);
    assert!(matches!(
        draw(vec![egui::Event::PointerMoved(first)]).0,
        Some(InspectorEdit::Drag {
            released: false,
            ..
        })
    ));
    let moved = origin + egui::vec2(20.0, 0.0);
    let (held_command, held_shapes) = draw(vec![egui::Event::PointerMoved(moved)]);
    assert!(
        held_shapes
            .iter()
            .all(|shape| text_position(&shape.shape, "—").is_none())
    );
    let Some(InspectorEdit::Drag {
        update:
            DragUpdate::Preview(EntityPropertyEdit::Component {
                component,
                property,
                value: Some(ComponentValue::Number(value)),
            }),
        released: false,
    }) = held_command
    else {
        panic!("expected a typed component preview while held");
    };
    assert_eq!(component, VISUAL_OFFSET_ID);
    assert_eq!(property, "x");
    assert!(value > 2.0);
    assert!(matches!(
        draw(vec![button(moved, false)]).0,
        Some(InspectorEdit::Drag {
            update: DragUpdate::Unchanged,
            released: true
        })
    ));
    assert!(draw(vec![]).0.is_none());

    let key_event = |key, pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let press = |key| key_event(key, true);
    assert!(draw(pointer_down()).0.is_none());
    assert!(matches!(
        draw(vec![egui::Event::PointerMoved(first)]).0,
        Some(InspectorEdit::Drag {
            released: false,
            ..
        })
    ));
    assert!(draw(vec![press(egui::Key::Escape)]).0.is_none());
    assert!(draw(vec![egui::Event::PointerMoved(moved)]).0.is_none());
    assert!(draw(vec![button(moved, false)]).0.is_none());
    assert!(draw(vec![key_event(egui::Key::Escape, false)]).0.is_none());

    assert!(draw(pointer_down()).0.is_none());
    assert!(draw(vec![button(origin, false)]).0.is_none());
    let (draft, shapes) = draw(vec![egui::Event::Text("2.5".into())]);
    assert!(draft.is_none());
    assert!(
        shapes
            .iter()
            .any(|shape| text_position(&shape.shape, "2.5").is_some())
    );
    assert!(draw(vec![press(egui::Key::Escape)]).0.is_none());
    assert!(
        draw(vec![key_event(egui::Key::Escape, false)]).0.is_none(),
        "Escape must discard valid numeric text after focus is lost"
    );
    assert!(draw(vec![]).0.is_none());

    assert!(draw(pointer_down()).0.is_none());
    assert!(draw(vec![button(origin, false)]).0.is_none());
    assert!(draw(vec![egui::Event::Text("65".into())]).0.is_none());
    let (invalid, shapes) = draw(vec![press(egui::Key::Enter)]);
    assert!(invalid.is_none());
    assert!(shapes.iter().any(|shape| {
        text_position(&shape.shape, "Enter a number between -64 and 64").is_some()
    }));

    assert!(draw(vec![key_event(egui::Key::Enter, false)]).0.is_none());
    assert!(draw(pointer_down()).0.is_none());
    assert!(draw(vec![button(origin, false)]).0.is_none());
    assert!(draw(vec![egui::Event::Text("3.5".into())]).0.is_none());
    let Some(InspectorEdit::Apply(EditCommand::SetEntityProperty {
        entities,
        property:
            EntityPropertyEdit::Component {
                component,
                property,
                value: Some(ComponentValue::Number(value)),
            },
        ..
    })) = draw(vec![press(egui::Key::Enter)]).0
    else {
        panic!("Enter should commit the typed component value");
    };
    assert_eq!(entities, ["tip", "second"]);
    assert_eq!(component, VISUAL_OFFSET_ID);
    assert_eq!(property, "x");
    assert_eq!(value, 3.5);
    assert!(draw(vec![key_event(egui::Key::Enter, false)]).0.is_none());
    Ok(())
}

#[test]
fn mixed_materials_keep_the_shared_mesh_selected_in_the_inspector() -> anyhow::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let session = EditSession::load(&root)?;
    let scene_id = "textured-materials";
    let scene = session.inspect_scene(scene_id)?.scene.entities().unwrap();
    let mut editor = EntityEditor::default();
    editor.refresh(scene_id, Some(scene), Some("swatch-both"));
    assert!(editor.select_entity(scene_id, scene, Some("swatch-constant"), true));
    let context = egui::Context::default();
    let output = context.run_ui(egui::RawInput::default(), |ui| {
        assert!(
            editor
                .inspector(
                    ui,
                    scene_id,
                    scene,
                    InspectorAssets {
                        project: None,
                        project_root: None,
                        meshes: &Default::default(),
                        textures: None,
                        previews: None,
                        scripts: None,
                        plugins: None,
                        script_details: None,
                        materials: session.project().materials(),
                        animation: None,
                        extensions: None,
                    },
                    InspectorMode::Idle
                )
                .is_none()
        );
    });
    fn collect<'a>(shape: &'a egui::Shape, labels: &mut Vec<&'a str>) {
        match shape {
            egui::Shape::Text(text) => labels.push(text.galley.text()),
            egui::Shape::Vec(children) => children.iter().for_each(|shape| collect(shape, labels)),
            _ => {}
        }
    }
    let mut labels = Vec::new();
    for entry in &output.shapes {
        collect(&entry.shape, &mut labels);
    }
    assert!(
        labels
            .windows(3)
            .any(|row| row == ["mesh/material-swatch", "Material", "Mixed values"]),
        "{labels:?}"
    );
    Ok(())
}

#[test]
fn inspector_draws_the_live_transform_and_preserves_a_pending_manual_value() {
    let mut scene = scene();
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), Some("tip"));
    editor.draft.as_mut().unwrap().transform.translation[0] = 3.75;
    scene.entities[0].transform.translation[0] = 6.25;
    let context = egui::Context::default();
    let draw = |editor: &mut EntityEditor, mode| {
        let output = context.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                editor.inspector(
                    ui,
                    "workshop",
                    &scene,
                    InspectorAssets {
                        project: None,
                        project_root: None,
                        meshes: &Default::default(),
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
            });
        });
        let mut labels = Vec::new();
        fn collect(shape: &egui::Shape, labels: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => labels.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, labels)),
                _ => {}
            }
        }
        for shape in output.shapes {
            collect(&shape.shape, &mut labels);
        }
        labels
    };
    let preview = draw(&mut editor, InspectorMode::ExternalPreview);
    assert!(preview.iter().any(|label| label == "6.25"), "{preview:?}");
    assert_eq!(
        editor.draft.as_ref().unwrap().transform.translation[0],
        3.75
    );
    let editable = draw(&mut editor, InspectorMode::Idle);
    assert!(editable.iter().any(|label| label == "3.75"), "{editable:?}");
}

#[test]
fn inspector_drag_and_text_edit_preserve_selected_entities_and_unrelated_axes() -> anyhow::Result<()>
{
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&path)?;
    let scene_id = "entity-workshop";
    let scene = session
        .inspect_scene(scene_id)?
        .scene
        .entities()
        .unwrap()
        .clone();
    let mut editor = EntityEditor::default();
    editor.refresh(scene_id, Some(&scene), Some("left-marker"));
    assert!(editor.select_entity(scene_id, &scene, Some("right-marker"), true));
    let context = egui::Context::default();
    let mut time = 0.0;
    let mut draw = |editor: &mut EntityEditor, events| {
        time += 1.0 / 30.0;
        let mut command = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 1000.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    if let Some(edit) = editor.inspector(
                        ui,
                        scene_id,
                        &scene,
                        InspectorAssets {
                            project: None,
                            project_root: None,
                            meshes: &Default::default(),
                            textures: None,
                            previews: None,
                            scripts: None,
                            plugins: None,
                            script_details: None,
                            materials: &Default::default(),
                            animation: None,
                            extensions: None,
                        },
                        InspectorMode::Idle,
                    ) {
                        assert!(command.replace(edit).is_none());
                    }
                });
            },
        );
        (command, output.shapes)
    };
    let (_, shapes) = draw(&mut editor, vec![]);
    let origin = shapes
        .iter()
        .find_map(|shape| text_position(&shape.shape, "—"))
        .expect("mixed translation X");
    let move_to = |point| egui::Event::PointerMoved(point);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    assert!(
        draw(&mut editor, vec![move_to(origin), button(origin, true)])
            .0
            .is_none()
    );
    let first = origin + egui::vec2(10.0, 0.0);
    assert!(matches!(
        draw(&mut editor, vec![move_to(first)]).0,
        Some(InspectorEdit::Drag {
            released: false,
            ..
        })
    ));
    let second = origin + egui::vec2(20.0, 0.0);
    let Some(InspectorEdit::Drag {
        update: DragUpdate::Preview(edit),
        released: false,
    }) = draw(&mut editor, vec![move_to(second)]).0
    else {
        panic!("expected one typed transform preview while held");
    };
    let EntityPropertyEdit::Transform {
        property: EntityTransformField::Translation,
        axis: EntityAxis::X,
        value,
    } = &edit
    else {
        panic!("unexpected command: {edit:?}")
    };
    let entities: Vec<_> = editor.selected_ids().map(str::to_owned).collect();
    assert_eq!(entities, ["left-marker", "right-marker"]);
    assert!(*value > scene.entities[3].transform.translation[0]);
    let value = *value;
    assert!(matches!(
        draw(&mut editor, vec![button(second, false)]).0,
        Some(InspectorEdit::Drag {
            update: DragUpdate::Unchanged,
            released: true
        })
    ));
    assert!(draw(&mut editor, vec![]).0.is_none());

    session.execute(EditCommand::SetEntityProperty {
        scene: scene_id.to_owned(),
        entities,
        property: edit,
    })?;
    let mut expected = scene.clone();
    for entity in &mut expected.entities[2..] {
        entity.transform.translation[0] = value;
    }
    assert_eq!(
        session.inspect_scene(scene_id)?.scene.entities(),
        Some(&expected)
    );
    session.execute(EditCommand::Undo {})?;
    assert_eq!(
        session.inspect_scene(scene_id)?.scene.entities(),
        Some(&scene)
    );
    assert!(!session.can_undo());

    let press = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let press_value = || vec![move_to(origin), button(origin, true)];
    let release_value = || vec![button(origin, false)];
    assert!(draw(&mut editor, press_value()).0.is_none());
    assert!(matches!(
        draw(&mut editor, vec![move_to(first)]).0,
        Some(InspectorEdit::Drag {
            released: false,
            ..
        })
    ));
    assert!(
        draw(&mut editor, vec![press(egui::Key::Escape)])
            .0
            .is_none()
    );
    assert!(draw(&mut editor, vec![button(first, false)]).0.is_none());
    assert_eq!(
        editor.draft.as_ref().unwrap().transform.translation[0],
        scene.entities[3].transform.translation[0]
    );

    assert!(draw(&mut editor, press_value()).0.is_none());
    assert!(draw(&mut editor, release_value()).0.is_none());
    assert!(
        draw(&mut editor, vec![egui::Event::Text("bad".into())])
            .0
            .is_none()
    );
    let (result, shapes) = draw(&mut editor, vec![press(egui::Key::Enter)]);
    assert!(result.is_none());
    assert!(
        shapes
            .iter()
            .any(|shape| text_position(&shape.shape, "Enter a finite number").is_some())
    );
    assert_eq!(
        session.inspect_scene(scene_id)?.scene.entities(),
        Some(&scene)
    );

    assert!(draw(&mut editor, press_value()).0.is_none());
    assert!(draw(&mut editor, release_value()).0.is_none());
    let equal_to_active = scene.entities[3].transform.translation[0];
    assert!(
        draw(
            &mut editor,
            vec![egui::Event::Text(equal_to_active.to_string())]
        )
        .0
        .is_none()
    );
    let (result, _) = draw(&mut editor, vec![press(egui::Key::Enter)]);
    let Some(InspectorEdit::Apply(command)) = result else {
        panic!("expected a typed value to unify the mixed axis");
    };
    session.execute(command)?;
    let after = session.inspect_scene(scene_id)?.scene.entities().unwrap();
    assert_eq!(after.entities[2].transform.translation[0], equal_to_active);
    assert_eq!(after.entities[3].transform.translation[0], equal_to_active);
    Ok(())
}

#[test]
fn selection_is_scoped_to_scene_and_explicit_clear_survives_refresh() {
    let scene = scene();
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), None);
    assert_eq!(editor.selected(), Some("root-b"));
    assert!(editor.select_entity("workshop", &scene, Some("tip"), false));
    assert_eq!(editor.draft.as_ref().unwrap().id, "tip");

    editor.refresh("other", Some(&scene), None);
    assert_eq!(editor.selected(), Some("root-b"));
    assert!(!editor.select_entity("workshop", &scene, Some("tip"), false));
    assert!(editor.select_entity("other", &scene, None, false));
    editor.refresh("workshop", Some(&scene), None);
    assert_eq!(editor.selected(), Some("tip"));
    editor.refresh("other", Some(&scene), None);
    assert_eq!(editor.selected(), None);
    assert!(editor.draft.is_none());

    let mut other_document = EntityEditor::default();
    other_document.refresh("other", Some(&scene), None);
    assert_eq!(other_document.selected(), Some("root-b"));
}

#[test]
fn removed_selection_cannot_activate_a_replacement() {
    let mut scene = scene();
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), Some("tip"));
    let removed = scene.entities.remove(0);
    assert!(!editor.select_entity("workshop", &scene, Some("tip"), false));
    editor.refresh("workshop", Some(&scene), Some("tip"));
    assert_eq!(editor.selected(), None);
    assert!(editor.draft.is_none());

    scene.entities.insert(0, removed);
    editor.refresh("workshop", Some(&scene), None);
    assert_eq!(editor.selected(), None);
    assert!(editor.select_entity("workshop", &scene, Some("tip"), false));
    editor.refresh("workshop", None, None);
    assert!(!editor.select_entity("workshop", &scene, Some("tip"), false));
    editor.refresh("workshop", Some(&scene), None);
    assert!(editor.draft.is_none());
}

#[test]
fn range_follows_visible_authored_order_and_deletion_keeps_other_members() {
    let mut scene = scene();
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), None);
    editor.select_row(&scene, "root-a", false, false);
    let first = editor.tree.index("first").unwrap();
    editor.tree.toggle(first);
    editor.select_row(&scene, "first", false, true);
    let selected = editor.active_selection().unwrap();
    assert_eq!(editor.selection_count(), 3);
    assert!(selected.contains("root-a") && selected.contains("second"));
    assert!(!selected.contains("tip"));
    assert_eq!(selected.active(), Some("first"));

    assert!(editor.select_entity("workshop", &scene, Some("tip"), true));
    assert_eq!(editor.selection_count(), 4);
    assert_eq!(editor.tree.row_index("tip"), Some(4));
    scene.entities.remove(0);
    editor.refresh("workshop", Some(&scene), None);
    assert_eq!(editor.selection_count(), 3);
    assert_eq!(editor.selected(), Some("root-a"));
    assert_eq!(editor.draft.as_ref().unwrap().id, "root-a");
}

#[test]
fn selected_ids_keep_hidden_members_in_authored_order() {
    let scene = scene();
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), Some("root-a"));
    assert!(editor.select_entity("workshop", &scene, Some("tip"), true));
    assert!(editor.set_expanded("root-a", false));
    assert_eq!(editor.tree.row_index("tip"), None);
    assert_eq!(editor.selected_ids().collect::<Vec<_>>(), ["tip", "root-a"]);

    assert!(editor.select_entity("workshop", &scene, Some("root-a"), true));
    assert_eq!(editor.selected(), Some("tip"));
    assert_eq!(editor.selected_ids().collect::<Vec<_>>(), ["tip"]);

    editor.clear_selection();
    assert_eq!(editor.selected_ids().next(), None);
}

#[test]
fn filtered_rows_reveal_ancestors_and_restore_disclosure_when_cleared() {
    let scene = scene();
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), None);
    editor.tree.toggle(editor.tree.index("root-a").unwrap());
    *editor.tree.filter_mut() = " TIP ".into();
    editor.tree.rebuild_rows();
    let visible: Vec<_> = editor
        .tree
        .rows()
        .iter()
        .map(|row| (editor.tree.id(row.node), row.depth))
        .collect();
    assert_eq!(visible, [("root-a", 0), ("first", 1), ("tip", 2)]);
    editor.select_row(&scene, "root-a", false, false);
    editor.select_row(&scene, "tip", false, true);
    assert_eq!(editor.selection_count(), 3);
    editor.tree.filter_mut().clear();
    editor.tree.rebuild_rows();
    assert_eq!(editor.tree.rows().len(), 2);
    editor.reveal_selected();
    assert_eq!(editor.tree.row_index("tip"), Some(4));
}

#[test]
fn disclosure_survives_reordering_and_clears_when_a_node_becomes_a_leaf() {
    let mut scene = scene();
    let mut tree = super::Tree::default();
    tree.refresh(&scene);
    let before = tree.index("root-a").unwrap();
    tree.toggle(before);
    scene.entities.rotate_left(1);
    tree.refresh(&scene);
    let after = tree.index("root-a").unwrap();
    assert_ne!(before, after);
    assert!(tree.is_collapsed(after));
    assert!(tree.row_index("tip").is_none());
    for entity in &mut scene.entities {
        if entity.parent.as_deref() == Some("root-a") {
            entity.parent = Some("root-b".into());
        }
    }
    tree.refresh(&scene);
    assert!(!tree.has_children(after));
    assert!(!tree.is_collapsed(after));
    assert!(tree.row_index("tip").is_some());
}

#[test]
fn hierarchy_refresh_uses_relevant_changes_and_resyncs_active_draft() {
    let mut scene = scene();
    let mut editor = EntityEditor::default();
    editor.refresh("workshop", Some(&scene), Some("tip"));
    let rebuilds = editor.tree.row_rebuilds();
    editor.draft.as_mut().unwrap().name = "Unsubmitted name".into();
    scene.entities[0].transform.translation[0] = 2.0;
    editor.refresh("workshop", Some(&scene), None);
    let draft = editor.draft.as_ref().unwrap();
    assert_eq!(draft.transform, scene.entities[0].transform);
    assert_eq!(draft.name, "Unsubmitted name");
    assert_eq!(editor.tree.row_rebuilds(), rebuilds);

    scene.entities[0].name = "Edited name".into();
    scene.entities[0].parent = Some("root-b".into());
    editor.refresh("workshop", Some(&scene), None);
    assert_eq!(editor.draft.as_ref().unwrap().name, "Edited name");
    assert_eq!(editor.tree.row_index("tip"), Some(1));
    assert_eq!(editor.tree.row_rebuilds(), rebuilds + 1);
    assert!(editor.tree.in_subtree(
        editor.tree.index("tip").unwrap(),
        editor.tree.index("root-b").unwrap()
    ));
}

#[test]
fn hierarchy_draws_only_viewport_rows_for_ten_thousand_entities() {
    let scene = EntityScene::new(
        (0..10000)
            .map(|index| entity(&format!("entity-{index}"), None))
            .collect(),
    );
    let context = egui::Context::default();
    let mut editor = EntityEditor::default();
    let frame = |editor: &mut EntityEditor, time, events| {
        let _ = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(310.0, 400.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    assert!(
                        editor
                            .browser(ui, "large", &scene, Default::default())
                            .is_none()
                    );
                });
            },
        );
    };
    frame(&mut editor, 0.0, vec![]);
    let rebuilds = editor.tree.row_rebuilds();
    assert_eq!(editor.tree.rows().len(), 10000);
    assert!((1..25).contains(&editor.rows_drawn.len()));
    frame(
        &mut editor,
        0.1,
        vec![
            egui::Event::PointerMoved(egui::pos2(150.0, 230.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -250.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    frame(&mut editor, 0.15, vec![]);
    assert!((1..25).contains(&editor.rows_drawn.len()));
    assert!(editor.rows_drawn.start > 0);
    assert_eq!(editor.tree.row_rebuilds(), rebuilds);

    assert!(editor.select_entity("large", &scene, Some("entity-9999"), false));
    frame(&mut editor, 0.2, vec![]);
    frame(&mut editor, 1.0, vec![]);
    frame(&mut editor, 1.1, vec![]);
    assert!((1..25).contains(&editor.rows_drawn.len()));
    assert!(editor.rows_drawn.contains(&9999), "{:?}", editor.rows_drawn);
    assert_eq!(editor.tree.row_rebuilds(), rebuilds);

    editor.set_filter("no matches".into());
    frame(&mut editor, 1.2, vec![]);
    assert_eq!(editor.scale_stats(), (0, 0, rebuilds + 1));
}

#[test]
fn hierarchy_virtualizes_long_sprite_rows_at_scaled_widths() -> anyhow::Result<()> {
    let texture = zeph_asset::AssetId::parse("texture/placeholder")?;
    for (count, zoom) in [(1_000, 1.25), (10_000, 2.0)] {
        let scene = EntityScene::new(
            (0..count)
                .map(|index| {
                    let mut row = entity(&format!("sprite-{index}"), None);
                    row.name = format!("Bewegliche Plattform im unteren Werkstattbereich {index}");
                    row.visual = Some(zeph_render::EntityVisual::Sprite {
                        texture: texture.clone(),
                        size: [1.0, 1.0],
                        facing: Default::default(),
                    });
                    row
                })
                .collect(),
        );
        let context = egui::Context::default();
        context.set_zoom_factor(zoom);
        let mut editor = EntityEditor::default();
        for frame in 0..3 {
            let _ = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(310.0 / zoom, 420.0 / zoom),
                    )),
                    time: Some(f64::from(frame) / 60.0),
                    ..Default::default()
                },
                |ui| {
                    editor.browser(ui, "large", &scene, Default::default());
                },
            );
        }
        let drawn = editor.rows_drawn.len();
        assert_eq!(context.zoom_factor(), zoom);
        assert_eq!(editor.tree.rows().len(), count);
        assert!(
            (1..25).contains(&drawn),
            "{count} rows at {zoom}x drew {drawn}"
        );
        eprintln!("{count} rows at {zoom}x drew {drawn} visible rows");
    }
    Ok(())
}

#[test]
fn keyboard_navigation_respects_disclosure_and_filter_focus() {
    let scene = scene();
    let context = egui::Context::default();
    let mut editor = EntityEditor::default();
    let mut time = 0.0;
    let mut frame =
        |editor: &mut EntityEditor, focus: Option<&str>, key: Option<egui::Key>, shift: bool| {
            time += 1.0 / 30.0;
            let modifiers = egui::Modifiers {
                shift,
                ..Default::default()
            };
            let _ = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(310.0, 400.0),
                    )),
                    time: Some(time),
                    modifiers,
                    events: key
                        .map(|key| egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers,
                        })
                        .into_iter()
                        .collect(),
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        if let Some(focus) = focus {
                            let id = ui.make_persistent_id((focus, "workshop"));
                            ui.memory_mut(|memory| memory.request_focus(id));
                        }
                        assert!(matches!(
                            editor.browser(ui, "workshop", &scene, Default::default()),
                            Some(HierarchyAction::SelectionChanged) | None
                        ));
                    });
                },
            );
        };
    frame(&mut editor, Some("entity-tree-focus"), None, false);
    frame(&mut editor, None, None, false);
    frame(&mut editor, None, Some(egui::Key::ArrowDown), false);
    assert_eq!(editor.selected(), Some("root-a"));
    frame(&mut editor, None, Some(egui::Key::ArrowLeft), false);
    assert_eq!(editor.tree.rows().len(), 2);
    frame(&mut editor, None, Some(egui::Key::ArrowRight), false);
    assert_eq!(editor.tree.rows().len(), 5);
    frame(&mut editor, None, Some(egui::Key::ArrowDown), true);
    assert_eq!(editor.selected(), Some("second"));
    assert_eq!(editor.selection_count(), 2);

    frame(&mut editor, Some("entity-filter"), None, false);
    frame(&mut editor, None, Some(egui::Key::ArrowDown), false);
    assert_eq!(editor.selected(), Some("second"));
    assert_eq!(editor.selection_count(), 2);
}
