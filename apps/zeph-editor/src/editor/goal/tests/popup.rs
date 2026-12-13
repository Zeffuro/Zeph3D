use super::*;

#[test]
fn tabbing_through_goal_position_preserves_untouched_axes() -> Result<()> {
    for edit_y in [false, true] {
        let root = tempfile::tempdir()?;
        let mut editor = shared_goal_editor(root.path(), 1)?;
        let before = editor.session.manifest_json()?;
        editor.invoke_action(ADD_GOAL, None)?;
        let mut expected = [-2.121_320_2, 0.750_125, 1.311_341_6e-7];
        editor.goal_setup.as_mut().unwrap().position = expected;
        let context = egui::Context::default();
        context.enable_accesskit();
        let mut frame = |events| {
            context
                .run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(470.0, 380.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        editor.show_goal_setup(ui.ctx());
                    },
                )
                .platform_output
                .accesskit_update
                .unwrap()
        };
        let key = |key, pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![]);
        frame(vec![]);
        let mut visited = Vec::new();
        for _ in 0..16 {
            frame(vec![key(egui::Key::Tab, true)]);
            let tree = frame(vec![key(egui::Key::Tab, false)]);
            let Some(label) = tree
                .nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .and_then(|(_, node)| node.label())
            else {
                continue;
            };
            if label.starts_with("Position ") {
                visited.push(label.to_owned());
                if label == "Position Y" && edit_y {
                    frame(vec![egui::Event::Text("1.25".into())]);
                    expected[1] = 1.25;
                }
            }
            if label == "Add Goal" {
                frame(vec![key(egui::Key::Enter, true)]);
                break;
            }
        }
        assert_eq!(visited, ["Position X", "Position Y", "Position Z"]);
        assert!(editor.goal_setup.is_none());
        let goal = editor.entities.selected().unwrap();
        let scene = &editor.session.project().scenes[0];
        let marker = scene
            .entities()
            .unwrap()
            .entities
            .iter()
            .find(|e| e.id == goal)
            .unwrap();
        assert_eq!(marker.transform.translation, expected);
        editor.invoke_action(UNDO, None)?;
        assert_eq!(editor.session.manifest_json()?, before);
    }
    Ok(())
}

fn text_center(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
    match shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            Some(text.visual_bounding_rect().center())
        }
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| text_center(s, label)),
        _ => None,
    }
}

#[test]
fn goal_setup_warns_only_while_a_clipping_label_is_selected() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_goal_editor(root.path(), 2)?;
    let before = editor.session.manifest_json()?;
    editor.invoke_action(ADD_GOAL, None)?;
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    for (label, warning) in [(None, false), (Some(6), true), (None, false)] {
        editor.goal_setup.as_mut().unwrap().label = label;
        let frame = |editor: &mut Editor| {
            context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(470.0, 380.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    editor.show_goal_setup(ui.ctx());
                },
            )
        };
        frame(&mut editor);
        let output = frame(&mut editor);
        let visible = |text| {
            output.shapes.iter().any(|shape| {
                text_center(&shape.shape, text).is_some_and(|p| shape.clip_rect.contains(p))
            })
        };
        assert_eq!(
            visible("Goal text may clip. Check the label in UI Design."),
            warning
        );
        assert!(visible("Add Goal") && visible("Cancel"));
        if warning {
            let revision = editor.session.revision();
            assert!(editor.goal_setup.as_ref().unwrap().caption.is_some());
            editor.invalidate_ui_authoring();
            assert_eq!(editor.session.revision(), revision);
            assert!(editor.goal_setup.as_ref().unwrap().caption.is_none());
            frame(&mut editor);
            assert!(matches!(
                editor.goal_setup.as_ref().unwrap().caption,
                Some((_, true))
            ));
        }
        assert_eq!(editor.session.manifest_json()?, before);
    }
    Ok(())
}

#[test]
fn goal_setup_accessible_choice_closes_the_menu_and_exposes_the_warning() -> Result<()> {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};

    let root = tempfile::tempdir()?;
    let mut editor = shared_goal_editor(root.path(), 2)?;
    editor.invoke_action(ADD_GOAL, None)?;
    let context = egui::Context::default();
    context.enable_accesskit();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let mut draw = |events| {
        context
            .run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(470.0, 380.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    editor.show_goal_setup(ui.ctx());
                },
            )
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
    };
    let click = |target_node| {
        egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        })
    };
    draw(vec![]);
    let initial = draw(vec![]);
    let combo = initial
        .iter()
        .find(|(_, n)| n.role() == Role::ComboBox)
        .unwrap()
        .0;
    draw(vec![click(combo)]);
    let popup = draw(vec![]);
    let option = popup
        .iter()
        .find(|(_, n)| n.label() == Some("Trail status (#6)"))
        .unwrap()
        .0;
    draw(vec![click(option)]);
    let selected = draw(vec![]);
    let field = &selected.iter().find(|(id, _)| *id == combo).unwrap().1;
    assert_eq!(field.value(), Some("Trail status (#6)"));
    assert!(
        field
            .description()
            .unwrap_or_default()
            .contains("Goal text may clip.")
    );
    assert!(!selected.iter().any(|(id, _)| *id == option));
    assert_eq!(editor.goal_setup.as_ref().unwrap().label, Some(6));
    Ok(())
}

fn pointer_frame(
    context: &egui::Context,
    editor: &mut Editor,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(940.0, 760.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            editor.show_goal_setup(ui.ctx());
        },
    )
}

fn click(context: &egui::Context, editor: &mut Editor, label: &str) {
    pointer_frame(context, editor, vec![]);
    let pos = pointer_frame(context, editor, vec![])
        .shapes
        .iter()
        .find_map(|shape| text_center(&shape.shape, label))
        .unwrap_or_else(|| panic!("Missing {label}"));
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    pointer_frame(
        context,
        editor,
        vec![egui::Event::PointerMoved(pos), button(true), button(false)],
    );
}

#[test]
fn goal_setup_accepts_a_fast_hud_label_click_after_cancel_and_reopen() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_goal_editor(root.path(), 1)?;
    let before = editor.session.manifest_json()?;
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    for attempt in 1..=2 {
        editor.invoke_action(ADD_GOAL, None)?;
        click(&context, &mut editor, "No HUD label");
        click(&context, &mut editor, "Trail status (#6)");
        assert_eq!(
            editor.goal_setup.as_ref().unwrap().label,
            Some(6),
            "attempt {attempt}"
        );
        click(&context, &mut editor, "Cancel");
        assert!(editor.goal_setup.is_none());
        pointer_frame(&context, &mut editor, vec![]);
        assert_eq!(editor.session.manifest_json()?, before);
    }
    Ok(())
}

#[test]
fn goal_setup_clears_only_the_restart_placement_error_when_declined() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = super::visibility::full_pause_editor(root.path())?;
    let before = editor.session.manifest_json()?;
    let revision = editor.session.revision();
    let context = egui::Context::default();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let option = "Add another Restart to Pause";
    editor.invoke_action(ADD_GOAL, None)?;
    click(&context, &mut editor, option);
    click(&context, &mut editor, "Add Goal");
    let error = editor
        .goal_setup
        .as_ref()
        .unwrap()
        .error
        .as_ref()
        .unwrap()
        .to_string();
    assert!(error.contains("Make room for Restart"));
    let visible = |editor: &mut Editor, message: &str| {
        pointer_frame(&context, editor, vec![])
            .shapes
            .iter()
            .any(|shape| text_center(&shape.shape, message).is_some())
    };
    assert!(visible(&mut editor, &error));
    click(&context, &mut editor, option);
    assert!(!editor.goal_setup.as_ref().unwrap().restart);
    assert!(!visible(&mut editor, &error));
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.manifest_json()?, before);
    click(&context, &mut editor, "Add Goal");
    assert!(editor.goal_setup.is_none());
    assert_eq!(editor.session.revision(), revision + 1);
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, before);

    editor.invoke_action(ADD_GOAL, None)?;
    editor.goal_setup.as_mut().unwrap().document = None;
    click(&context, &mut editor, option);
    click(&context, &mut editor, "Add Goal");
    let changed = "The UI document changed. Reopen Goal / Finish to review the HUD.";
    assert!(visible(&mut editor, changed));
    click(&context, &mut editor, option);
    assert!(!editor.goal_setup.as_ref().unwrap().restart);
    assert!(visible(&mut editor, changed));
    assert_eq!(editor.session.manifest_json()?, before);
    Ok(())
}
