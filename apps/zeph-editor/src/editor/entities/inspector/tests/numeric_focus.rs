use super::{EditCommand, Event, Key, Replay, SCENE, egui, position, scene_entities};
use crate::editor::workbench_inspector::property_number_text;

const PREFAB: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"workshop",
    "prefabs":{"stand":{"version":1,"entities":[
        {"id":"cube","name":"Cube","visual":{"type":"cube"},
         "transform":{"translation":[1.2345679,2,3]},
         "components":[{"type":"zeph/visual-offset","version":1,"fields":{"x":4.876543}},
                       {"type":"zeph/visual-yaw","version":1,"fields":{"yaw":37.5}}]}
    ]}},
    "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"left","name":"Instance"}],
                    "prefab_instances":[{"anchor":"left","prefab":"stand"}]}}]
}"#;

#[test]
fn narrow_transform_keeps_hundredths_inside_the_number_field() -> anyhow::Result<()> {
    let mut replay = Replay::from_manifest(
        br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"cube","name":"Cube","visual":{"type":"cube"},
                 "transform":{"translation":[0,0.05,0]}}
            ]}}]
    }"#,
    )?;
    replay.context.enable_accesskit();
    let original = replay.editor.session.manifest_json()?;
    for width in [83.5, 95.0, 185.0] {
        replay.width = width;
        let output = replay.draw(vec![]);
        let (digits, clip) = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(text) if text.galley.text() == "0.05" => {
                    Some((text.visual_bounding_rect(), s.clip_rect))
                }
                _ => None,
            })
            .expect("Translation Y value");
        assert!(
            clip.contains_rect(digits),
            "{width}: {digits:?} outside {clip:?}"
        );
        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
        let field = tree
            .nodes
            .iter()
            .find(|(_, n)| n.numeric_value() == Some(f64::from(0.05_f32)))
            .expect("Translation Y")
            .1
            .bounds()
            .unwrap();
        let reset = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Reset Translation Y"))
            .expect("Reset Translation Y")
            .1
            .bounds()
            .unwrap();
        assert!(
            field.x1 <= reset.x0 && reset.x1 <= f64::from(width) + 1.0,
            "{width}: {field:?} {reset:?}"
        );
    }
    assert_eq!(replay.editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn inspector_component_number_keeps_default_clear_of_value_and_units() -> anyhow::Result<()> {
    for zoom in [1.0, 1.25, 1.5, 2.0] {
        for width in [281.0, 230.0, 246.0, 335.0, 400.0, 190.0, 125.0, 95.0] {
            let mut replay = prefab_inspector(Some("visual offset"))?;
            let original = replay.editor.session.manifest_json()?;
            replay.width = width;
            replay.context.set_zoom_factor(zoom);
            replay.draw(vec![]);
            for focused in [false, true] {
                if focused {
                    focus_number(&mut replay, "Visual Offset X", 4.876_543);
                }
                let output = replay.draw(vec![]);
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                let action = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some("Default Visual Offset X"))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                let (_, control) = tree
                    .nodes
                    .iter()
                    .find(|(id, n)| {
                        if focused {
                            *id == tree.focus
                        } else {
                            n.numeric_value() == Some(f64::from(4.876_543_f32))
                        }
                    })
                    .unwrap();
                let field = control.bounds().unwrap();
                let units = if control.value().is_some_and(|v| v.ends_with(" scene units")) {
                    assert!(!focused);
                    None
                } else {
                    let unit = tree
                        .nodes
                        .iter()
                        .find(|(_, n)| {
                            n.role() == egui::accesskit::Role::Label
                                && n.value() == Some("scene units")
                        })
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap();
                    assert!(
                        field.x1 <= unit.x0 || field.y1 <= unit.y0,
                        "{field:?} and {unit:?}"
                    );
                    Some(unit)
                };
                for content in [Some(field), units].into_iter().flatten() {
                    assert!(
                        content.x1 <= action.x0
                            || content.y0 >= action.y1
                            || content.y1 <= action.y0,
                        "width {width}, zoom {zoom}, focused {focused}, content {content:?} overlaps reset {action:?}"
                    );
                    assert!(
                        content.x0 >= 0.0 && content.x1.max(action.x1) <= f64::from(width) + 1.0,
                        "width {width}, zoom {zoom}, focused {focused}, content {content:?}, reset {action:?}"
                    );
                }
                assert!(position(&output, "4.876543").is_some());
            }
            replay.press(Key::Tab);
            replay.draw(vec![]);
            assert_eq!(replay.editor.session.manifest_json()?, original);
            assert!(!replay.editor.session.can_undo());
        }
    }
    Ok(())
}

#[test]
fn inspector_component_default_click_resets_only_the_number_and_undo_restores_it()
-> anyhow::Result<()> {
    for width in [95.0, 230.0, 281.0, 400.0] {
        let mut replay = prefab_inspector(Some("visual offset"))?;
        let original = replay.editor.session.manifest_json()?;
        replay.width = width;
        replay.draw(vec![]);
        let tree = replay
            .draw(vec![])
            .platform_output
            .accesskit_update
            .unwrap();
        let action = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Default Visual Offset X"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let pos = egui::pos2(
            action.x0 as f32 + 3.0,
            ((action.y0 + action.y1) / 2.0) as f32,
        );
        let click = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        replay.draw(vec![Event::PointerMoved(pos), click(true), click(false)]);
        let reset = replay
            .draw(vec![])
            .platform_output
            .accesskit_update
            .unwrap();
        assert!(
            !reset
                .nodes
                .iter()
                .any(|(_, node)| node.numeric_value() == Some(f64::from(4.876_543_f32))),
            "width {width}"
        );
        assert!(
            reset
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Default Visual Offset X")
                    && node.is_disabled())
        );
        assert_eq!(replay.editor.session.undo_history().count(), 1);
        replay.editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(replay.editor.session.manifest_json()?, original);
    }
    Ok(())
}

#[test]
fn inspector_component_fractional_limits_fit_without_losing_precision() -> anyhow::Result<()> {
    for (component, key, label, value) in [
        ("zeph/foliage-wind", "frequency", "Frequency", 0.1_f32),
        ("zeph/box-collider-2d", "width", "Width", 0.001_f32),
    ] {
        let mut manifest: serde_json::Value = serde_json::from_slice(PREFAB)?;
        if component == "zeph/box-collider-2d" {
            manifest["scenes"][0]["projection"] = "orthographic".into();
        } else {
            manifest["scenes"][0]["hdr"] = serde_json::json!({});
        }
        manifest["prefabs"]["stand"]["entities"][0]["components"] = serde_json::json!([{
            "type": component, "version": 1, "fields": { (key): value }
        }]);
        for width in [281.0, 300.0, 230.0, 150.0, 95.0] {
            let mut replay = prefab_inspector_from(&serde_json::to_vec(&manifest)?, Some(key))?;
            let original = replay.editor.session.manifest_json()?;
            replay.width = width;
            replay.draw(vec![]);
            for focused in [false, true] {
                if focused {
                    focus_number(&mut replay, label, value);
                }
                let output = replay.draw(vec![]);
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                assert!(position(&output, &value.to_string()).is_some());
                let action_name = format!("Default {label}");
                let action = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(action_name.as_str()))
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                let field = tree
                    .nodes
                    .iter()
                    .find(|(id, node)| {
                        if focused {
                            *id == tree.focus
                        } else {
                            node.numeric_value() == Some(f64::from(value))
                        }
                    })
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                assert!(
                    field.x1 <= f64::from(width) + 1.0
                        && (field.x1 <= action.x0 || field.y0 >= action.y1),
                    "{label} at {width}, focused {focused}, field {field:?}, action {action:?}"
                );
            }
            replay.press(Key::Tab);
            let output = replay.draw(vec![]);
            assert!(
                !output
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .any(|(_, node)| node.live().is_some())
            );
            assert_eq!(replay.editor.session.manifest_json()?, original);
            assert!(!replay.editor.session.can_undo());
        }
    }
    Ok(())
}

#[test]
fn equal_inspector_axes_keep_distinct_names_through_tab_focus() -> anyhow::Result<()> {
    let mut replay = prefab_inspector(Some("rotation"))?;
    let original = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    let mut targets = std::collections::HashSet::new();
    for label in ["Rotation X", "Rotation Y", "Rotation Z"] {
        assert!(targets.insert(focus_number(&mut replay, label, 0.0)));
    }
    replay.press(Key::Tab);
    replay.draw(vec![]);
    assert_eq!(replay.editor.session.manifest_json()?, original);
    assert_eq!(replay.editor.session.revision(), revision);
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

#[test]
fn untouched_inspector_transform_number_keeps_the_inherited_value() -> anyhow::Result<()> {
    exercise_numeric_focus("Translation X", 1.234_567_9, None)
}

#[test]
fn untouched_inspector_component_number_keeps_the_inherited_value() -> anyhow::Result<()> {
    exercise_numeric_focus("Visual Offset X", 4.876_543, Some("visual offset"))
}

#[test]
fn inspector_component_axis_actions_name_the_property_and_keep_tab_order() -> anyhow::Result<()> {
    let mut replay = prefab_inspector(Some("visual offset"))?;
    let original = replay.editor.session.manifest_json()?;
    let output = replay.draw(vec![]);
    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
    for axis in ["X", "Y", "Z"] {
        assert!(position(&output, axis).is_some());
        let name = format!("Default Visual Offset {axis}");
        let (_, button) = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == egui::accesskit::Role::Button && node.label() == Some(name.as_str())
            })
            .unwrap_or_else(|| panic!("Missing {name}"));
        assert_eq!(button.is_disabled(), axis != "X");
        if axis != "X" {
            assert_eq!(button.description(), Some("Using the component default"));
        }
    }

    let x = focus_number(&mut replay, "Visual Offset X", 4.876_543);
    replay.press(Key::Tab);
    let next = replay
        .draw(vec![])
        .platform_output
        .accesskit_update
        .unwrap();
    assert_ne!(next.focus, x);
    let (_, focused) = next.nodes.iter().find(|(id, _)| *id == next.focus).unwrap();
    assert!(next.nodes.iter().any(|(id, node)| {
        focused.labelled_by().contains(id) && node.value() == Some("Visual Offset Y")
    }));
    assert_eq!(replay.editor.session.manifest_json()?, original);
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

#[test]
fn untouched_inspector_component_number_preserves_fractional_range_endpoint() {
    let minimum = f64::from(0.1_f32);
    let range = minimum..=10.0;
    let formatter = egui::style::NumberFormatter::new(|_, _| "0.1".into());
    assert!(!range.contains(&0.1));
    assert_eq!(
        property_number_text(&formatter, minimum, 1..=4, Some(&range)).parse::<f64>(),
        Ok(minimum)
    );
}

#[test]
fn focused_inspector_component_number_exposes_help_units_and_prefab_origin() -> anyhow::Result<()> {
    let mut replay = prefab_inspector(Some("visual yaw"))?;
    let original = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    let history = replay.editor.session.undo_history().count();

    let focused = focus_number(&mut replay, "Yaw", 37.5);
    let update = replay
        .draw(vec![])
        .platform_output
        .accesskit_update
        .unwrap();
    assert_eq!(update.focus, focused);
    let node = update.nodes.iter().find(|(id, _)| *id == focused).unwrap();
    let description = node
        .1
        .description()
        .expect("focused Yaw needs a description");
    assert!(description.contains("Turn the model around its local Y axis."));
    assert!(description.contains("degrees"));
    assert!(description.contains("This property follows its prefab source."));
    assert!(!description.contains("Reset unavailable"));

    replay.press(Key::Tab);
    replay.draw(vec![]);
    assert_eq!(replay.editor.session.manifest_json()?, original);
    assert_eq!(replay.editor.session.revision(), revision);
    assert_eq!(replay.editor.session.undo_history().count(), history);
    assert!(!replay.editor.session.is_dirty());
    Ok(())
}

#[test]
fn focused_inspector_component_number_exposes_unavailable_default_reason() -> anyhow::Result<()> {
    let mut manifest: serde_json::Value = serde_json::from_slice(PREFAB)?;
    manifest["prefabs"]["stand"]["entities"][0]["components"][1]["fields"] = serde_json::json!({});
    let mut replay = prefab_inspector_from(&serde_json::to_vec(&manifest)?, Some("visual yaw"))?;
    let original = replay.editor.session.manifest_json()?;
    let target = focus_number(&mut replay, "Yaw", 0.0);
    let update = replay
        .draw(vec![])
        .platform_output
        .accesskit_update
        .unwrap();
    assert_eq!(update.focus, target);
    let (_, field) = update.nodes.iter().find(|(id, _)| *id == target).unwrap();
    assert!(update.nodes.iter().any(|(id, node)| {
        node.role() == egui::accesskit::Role::Label
            && node.value() == Some("Yaw")
            && field.labelled_by().contains(id)
    }));
    let description = field
        .description()
        .expect("Focused Yaw needs a description");
    assert!(
        description.contains("Reset unavailable. Using the component default."),
        "{description}"
    );
    let (button, _) = update
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Default Yaw") && node.is_disabled())
        .expect("Default Yaw must stay disabled");
    replay.press(Key::Tab);
    assert_ne!(
        replay
            .draw(vec![])
            .platform_output
            .accesskit_update
            .unwrap()
            .focus,
        *button
    );
    assert_eq!(replay.editor.session.manifest_json()?, original);
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

#[test]
fn focused_inspector_component_number_exposes_mixed_values_and_origins() -> anyhow::Result<()> {
    let mut manifest: serde_json::Value = serde_json::from_slice(PREFAB)?;
    manifest["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id": "other", "name": "Other cube", "visual": {"type": "cube"},
            "components": [{"type": "zeph/visual-yaw", "version": 1, "fields": {}}]
        }));
    let mut replay = Replay::from_manifest(&serde_json::to_vec(&manifest)?)?;
    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    let inherited = scene
        .entities
        .iter()
        .find(|entity| scene.prefab_member(&entity.id).is_some())
        .unwrap()
        .id
        .clone();
    assert!(
        replay
            .editor
            .entities
            .select_entity(SCENE, scene, Some("other"), false)
    );
    assert!(
        replay
            .editor
            .entities
            .select_entity(SCENE, scene, Some(&inherited), true)
    );
    replay.context.enable_accesskit();
    replay.click("Search properties");
    replay.draw(vec![Event::Text("visual yaw".into())]);

    let before = replay.editor.session.manifest_json()?;
    let target = focus_number(&mut replay, "Yaw", 37.5);
    let update = replay
        .draw(vec![])
        .platform_output
        .accesskit_update
        .unwrap();
    assert_eq!(update.focus, target);
    let (_, node) = update.nodes.iter().find(|(id, _)| *id == target).unwrap();
    let description = node.description().expect("Mixed Yaw needs a description");
    assert!(description.contains("Mixed values."), "{description}");
    assert!(description.contains("The selection includes properties with different sources."));
    replay.press(Key::Tab);
    assert_eq!(replay.editor.session.manifest_json()?, before);
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

#[test]
fn inspector_component_number_exposes_a_live_validation_message() -> anyhow::Result<()> {
    const ERROR: &str = "Enter a number between -180 and 180";
    let mut replay = prefab_inspector(Some("visual yaw"))?;
    let original = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();

    focus_number(&mut replay, "Yaw", 37.5);
    replay.draw(vec![Event::Text("201".into())]);
    replay.press(Key::Enter);
    let output = replay.draw(vec![]);
    assert!(position(&output, ERROR).is_some());
    let update = output.platform_output.accesskit_update.unwrap();
    let (_, message) = update
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == egui::accesskit::Role::Label && node.value() == Some(ERROR)
        })
        .expect("Missing accessible validation message");
    assert_eq!(message.live(), Some(egui::accesskit::Live::Polite));

    focus_number(&mut replay, "Yaw", 37.5);
    replay.draw(vec![Event::Text("37.5".into())]);
    replay.press(Key::Enter);
    assert!(position(&replay.draw(vec![]), ERROR).is_none());
    assert_eq!(replay.editor.session.manifest_json()?, original);
    assert_eq!(replay.editor.session.revision(), revision);
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

fn prefab_inspector(search: Option<&str>) -> anyhow::Result<Replay> {
    prefab_inspector_from(PREFAB, search)
}

fn prefab_inspector_from(manifest: &[u8], search: Option<&str>) -> anyhow::Result<Replay> {
    let mut replay = Replay::from_manifest(manifest)?;
    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    let member = scene
        .entities
        .iter()
        .find(|entity| scene.prefab_member(&entity.id).is_some())
        .unwrap()
        .id
        .clone();
    assert!(
        replay
            .editor
            .entities
            .select_entity(SCENE, scene, Some(&member), false)
    );
    replay.context.enable_accesskit();
    if let Some(search) = search {
        replay.click("Search properties");
        replay.draw(vec![Event::Text(search.to_owned())]);
    }
    Ok(replay)
}

fn exercise_numeric_focus(label: &str, value: f32, search: Option<&str>) -> anyhow::Result<()> {
    let mut replay = prefab_inspector(search)?;
    let original = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    let history = replay.editor.session.undo_history().count();

    focus_number(&mut replay, label, value);
    replay.press(Key::Tab);
    replay.draw(vec![]);
    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    assert_eq!(
        replay.editor.session.revision(),
        revision,
        "Leaving {label} without typing committed an edit"
    );
    assert_eq!(replay.editor.session.manifest_json()?, original);
    assert!(scene.prefab_instances[0].overrides.is_empty());
    assert!(!replay.editor.session.is_dirty());
    assert_eq!(replay.editor.session.undo_history().count(), history);

    if search.is_none() {
        const ERROR: &str = "Enter a finite number";
        focus_number(&mut replay, label, value);
        replay.draw(vec![Event::Text("bad".to_owned())]);
        replay.press(Key::Enter);
        assert!(position(&replay.draw(vec![]), ERROR).is_some());
        focus_number(&mut replay, label, value);
        replay.draw(vec![Event::Text(value.to_string())]);
        replay.press(Key::Enter);
        assert!(position(&replay.draw(vec![]), ERROR).is_none());
        assert_eq!(replay.editor.session.manifest_json()?, original);
        assert_eq!(replay.editor.session.undo_history().count(), history);
    }

    focus_number(&mut replay, label, value);
    replay.draw(vec![Event::Text("1.75".to_owned())]);
    replay.press(Key::Enter);
    assert_eq!(replay.editor.session.revision(), revision + 1);
    assert_eq!(replay.editor.session.undo_history().count(), history + 1);
    assert!(
        !scene_entities(&replay.editor.session, SCENE)
            .unwrap()
            .prefab_instances[0]
            .overrides
            .is_empty()
    );
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, original);
    Ok(())
}

fn focus_number(replay: &mut Replay, label: &str, value: f32) -> egui::accesskit::NodeId {
    let named = |tree: &egui::accesskit::TreeUpdate, field: &egui::accesskit::Node| {
        tree.nodes
            .iter()
            .any(|(id, node)| field.labelled_by().contains(id) && node.value() == Some(label))
    };
    let tree = replay
        .draw(vec![])
        .platform_output
        .accesskit_update
        .unwrap();
    let target = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == egui::accesskit::Role::SpinButton
                && node.numeric_value() == Some(f64::from(value))
                && named(&tree, node)
        })
        .unwrap_or_else(|| panic!("Missing {label} spinner"))
        .0;
    for _ in 0..50 {
        if replay
            .context
            .memory(|memory| memory.focused().map(|id| id.accesskit_id()))
            == Some(target)
        {
            let focused = replay
                .draw(vec![])
                .platform_output
                .accesskit_update
                .unwrap();
            assert_eq!(focused.focus, target);
            assert!(
                focused
                    .nodes
                    .iter()
                    .any(|(id, node)| *id == target && named(&focused, node))
            );
            return target;
        }
        replay.press(Key::Tab);
    }
    panic!("Tab did not reach {label}");
}
