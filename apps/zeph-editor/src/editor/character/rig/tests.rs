use std::fs;

use egui::accesskit::{Action, ActionData, ActionRequest, Role, TreeId};
use zeph_input::{Control, Device, DeviceKind, Event, Key, Modifiers};
use zeph_render::editing::EditSession;

use super::*;
use crate::editor::{
    Document,
    actions::{FOLLOW_LIVE_SCENE, REDO, UNDO},
    play,
};

const PROJECT: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"level",
    "scenes":[{"id":"level","title":"Level","projection":"perspective","background":[0,0,0],
        "geometry":{"type":"entities","entities":[
            {"id":"floor","name":"Floor","visual":{"type":"cube"},
             "transform":{"translation":[0,-1,0],"scale":[20,1,20]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]}
        ]}}]
}"#;

fn camera_distance(editor: &mut Editor) -> Result<f64> {
    Ok(play_camera(editor)?.0)
}

fn play_camera(editor: &mut Editor) -> Result<(f64, bool)> {
    editor.change_play(play::Command::Start)?;
    let frame = editor.inspect_play_frame(None)?;
    let capture = editor
        .play
        .session
        .as_ref()
        .unwrap()
        .renderer
        .camera_captures_pointer();
    editor.change_play(play::Command::Stop)?;
    let distance = frame["character"]["camera_distance"]
        .as_f64()
        .context("missing live camera distance")?;
    Ok((distance, capture))
}

#[test]
fn camera_pitch_focus_preserves_authored_values() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = br#"{
        "version":1,"title":"Project","default_scene":"level",
        "scenes":[{"id":"level","title":"Level","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"actor","name":"Actor"}]}}]
    }"#;
    let session = EditSession::read_manifest(&manifest[..])?;
    let mut editor = Editor::from_session(session, root.path(), None);
    let mut original = default_character("actor".into());
    original.camera.pitch = -0.375;
    original.camera.look.pivot_offset = [1.234567, -3.456789];
    editor.apply_edit(EditCommand::SetCharacter {
        scene: "level".into(),
        character: Some(Box::new(original.clone())),
    })?;
    let revision = editor.session.revision();
    let history = editor.session.undo_history().count();
    let context = egui::Context::default();
    context.enable_accesskit();
    context.set_zoom_factor(1.25);
    context.global_style_mut(|style| style.animation_time = 0.0);
    let draw = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(205.0, 1500.0),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.character_controller_inspector(ui),
        )
    };
    let output = draw(&mut editor, Vec::new());
    let camera_header = output
        .shapes
        .iter()
        .find_map(|entry| match &entry.shape {
            egui::Shape::Text(text) if text.galley.text() == "Gameplay Camera" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("Gameplay Camera heading");
    let pointer = |pressed| egui::Event::PointerButton {
        pos: camera_header,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    draw(
        &mut editor,
        vec![
            egui::Event::PointerMoved(camera_header),
            pointer(true),
            pointer(false),
        ],
    );
    let output = draw(&mut editor, Vec::new());
    let tree = output.platform_output.accesskit_update.unwrap();
    let key_events = |key| {
        [true, false]
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                modifiers: egui::Modifiers::NONE,
                repeat: false,
            })
            .to_vec()
    };
    for (label, value) in [
        ("Pivot right offset", original.camera.look.pivot_offset[0]),
        ("Pivot forward offset", original.camera.look.pivot_offset[1]),
        ("Minimum pitch", original.camera.look.pitch_limits[0]),
        ("Maximum pitch", original.camera.look.pitch_limits[1]),
        ("Starting pitch", original.camera.pitch),
    ] {
        let id = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == egui::accesskit::Role::SpinButton
                    && node.numeric_value() == Some(f64::from(value))
            })
            .unwrap_or_else(|| panic!("Missing {label} spinner"))
            .0;
        for _ in 0..50 {
            if context.memory(|memory| memory.focused().map(|focused| focused.accesskit_id()))
                == Some(id)
            {
                break;
            }
            draw(&mut editor, key_events(egui::Key::Tab));
        }
        assert_eq!(
            context.memory(|memory| memory.focused().map(|focused| focused.accesskit_id())),
            Some(id),
            "Tab did not reach {label}"
        );
    }
    let current = editor.editable_character_settings().unwrap();
    assert_eq!(
        current.camera.look.pivot_offset,
        original.camera.look.pivot_offset
    );
    assert_eq!(
        current.camera.look.pitch_limits,
        original.camera.look.pitch_limits
    );
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.undo_history().count(), history);

    draw(&mut editor, vec![egui::Event::Text("0.12".into())]);
    assert_eq!(
        editor.editable_character_settings().unwrap().camera.pitch,
        0.12
    );
    assert_eq!(editor.session.revision(), revision + 1);
    draw(&mut editor, key_events(egui::Key::ArrowUp));
    draw(&mut editor, key_events(egui::Key::Tab));
    assert_eq!(
        editor.editable_character_settings().unwrap().camera.pitch,
        0.13
    );
    assert_eq!(editor.session.revision(), revision + 2);
    Ok(())
}

#[test]
fn player_rig_actions_create_distinct_cameras_and_preserve_edit_history() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root.path(), None));
    editor.document = Some(document);

    editor.invoke_action(FIRST_PERSON_RIG, None)?;
    assert_eq!(camera_distance(&mut editor)?, 0.0);
    let authored = scene_entities(&editor.session, "level").unwrap();
    assert_eq!(authored.entities.len(), 4);
    assert_eq!(editor.session.undo_history().count(), 1);
    let controller = authored.character.as_ref().unwrap();
    let actor = controller.actor.clone();
    let body = authored
        .entities
        .iter()
        .find(|entity| Some(&entity.id) == controller.first_person_body.as_ref())
        .unwrap();
    assert_eq!(body.name, "Player Body");
    assert_eq!(body.parent.as_deref(), Some(actor.as_str()));
    let starter = body
        .visual
        .as_ref()
        .and_then(|visual| match visual {
            EntityVisual::Skinned { asset, .. } => Some(asset.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(controller.locomotion.as_ref().unwrap().visual, body.id);
    let pivot = controller.camera_pivot.clone().unwrap();
    let pivot = authored
        .entities
        .iter()
        .find(|entity| entity.id == pivot)
        .unwrap();
    assert_eq!(pivot.parent.as_deref(), Some(actor.as_str()));
    assert_eq!(pivot.transform.translation, [0.0, 1.6, 0.0]);

    editor.invoke_action(UNDO, None)?;
    let authored = scene_entities(&editor.session, "level").unwrap();
    assert_eq!(authored.entities.len(), 1);
    assert!(authored.character.is_none());
    editor.invoke_action(THIRD_PERSON_RIG, None)?;
    assert!(camera_distance(&mut editor)? > 3.0);
    let actor = editor.entities.selected().unwrap().to_owned();
    let authored = scene_entities(&editor.session, "level").unwrap();
    let controller = authored.character.as_ref().unwrap();
    let locomotion = controller.locomotion.clone().unwrap();
    let skin = editor.session.project().animation_asset(&starter).unwrap();
    assert_eq!(skin.clips().len(), 4);
    assert_eq!(fs::read_dir(root.path().join("assets/anim"))?.count(), 1);
    verify_animation(&mut editor, &actor, &locomotion.visual)?;

    let mut controller = editor.editable_character_settings().unwrap();
    controller.camera.auto_orbit_degrees_per_second = 90.0;
    let third_person_camera = controller.camera;
    let mut first_person_camera = third_person_camera;
    first_person_camera.look.perspective = CameraPerspective::FirstPerson;
    editor.apply_edit(EditCommand::SetCharacter {
        scene: "level".into(),
        character: Some(Box::new(controller)),
    })?;
    let authored_camera = |editor: &Editor| editor.editable_character_settings().unwrap().camera;

    editor.create_entity_preset(Preset::Camera, None)?;
    let mut cameras = editor.camera_scene().unwrap().cameras.clone();
    cameras.play = Some(editor.selected_placed_camera().unwrap().id.clone());
    editor.apply_edit(EditCommand::SetSceneCameras {
        scene: "level".into(),
        cameras: cameras.clone(),
    })?;
    editor.create_player_rig(CameraPerspective::FirstPerson, Some(&actor))?;
    assert_eq!(authored_camera(&editor), first_person_camera);
    assert_eq!(camera_distance(&mut editor)?, 0.0);
    let rig_views = &editor.camera_scene().unwrap().cameras;
    assert!(rig_views.play.is_none());
    assert_eq!(rig_views.views, cameras.views);
    assert_eq!(
        scene_entities(&editor.session, "level")
            .unwrap()
            .entities
            .len(),
        5
    );

    editor.invoke_action(UNDO, None)?;
    assert_eq!(authored_camera(&editor), third_person_camera);
    assert_eq!(editor.camera_scene().unwrap().cameras.play, cameras.play);
    assert!(camera_distance(&mut editor)? > 3.0);
    editor.invoke_action(REDO, None)?;
    assert_eq!(authored_camera(&editor), first_person_camera);
    assert!(editor.camera_scene().unwrap().cameras.play.is_none());
    assert_eq!(camera_distance(&mut editor)?, 0.0);
    editor.save_project()?;
    drop(editor);

    let (_, reopened) = Document::load(&manifest)?;
    let controller = scene_entities(&reopened, "level")
        .unwrap()
        .character
        .as_ref()
        .unwrap();
    assert_eq!(controller.actor, actor);
    assert_eq!(controller.camera, first_person_camera);
    assert!(controller.camera_pivot.is_some());
    assert!(controller.first_person_body.is_some());
    assert_eq!(controller.locomotion.as_ref(), Some(&locomotion));
    Ok(())
}

#[test]
fn camera_authoring_surfaces_edit_independent_perspectives() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root.path(), None));
    editor.document = Some(document);
    editor.invoke_action(THIRD_PERSON_RIG, None)?;
    let legacy = editor.editable_character_settings().unwrap();

    let context = egui::Context::default();
    context.enable_accesskit();
    context.global_style_mut(|style| style.animation_time = 0.0);
    let draw = |editor: &mut Editor, settings: bool, events| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 1000.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                ui.push_id(settings, |ui| {
                    if settings {
                        editor.character_settings(ui);
                    } else {
                        editor.character_controller_inspector(ui);
                    }
                });
            },
        )
    };
    let click_at = |editor: &mut Editor, settings, pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            editor,
            settings,
            vec![egui::Event::PointerMoved(pos), button(true), button(false)],
        );
    };
    let click = |editor: &mut Editor, settings, label| {
        let output = draw(editor, settings, Vec::new());
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| camera_label_position(&shape.shape, label))
            .unwrap_or_else(|| panic!("missing {label}"));
        click_at(editor, settings, pos);
    };
    let action = |action, target_node, data| {
        egui::Event::AccessKitActionRequest(ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node,
            data,
        })
    };
    let offset_control = |editor: &mut Editor, settings, label: &str| {
        let nodes = draw(editor, settings, Vec::new())
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes;
        let (id, field) = nodes
            .iter()
            .find(|(_, field)| {
                field.role() == Role::SpinButton
                    && nodes.iter().any(|(id, node)| {
                        field.labelled_by().contains(id) && node.value() == Some(label)
                    })
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        let bounds = field.bounds().unwrap();
        (
            *id,
            egui::pos2(
                (bounds.x0 + bounds.x1) as f32 * 0.5,
                (bounds.y0 + bounds.y1) as f32 * 0.5,
            ),
        )
    };
    let edit_offset = |editor: &mut Editor, label, value| {
        let (id, _) = offset_control(editor, false, label);
        draw(
            editor,
            false,
            vec![action(
                Action::SetValue,
                id,
                Some(ActionData::NumericValue(value)),
            )],
        );
    };
    let reset_offset = |editor: &mut Editor, settings, label| {
        let nodes = draw(editor, settings, Vec::new())
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes;
        let name = format!("Reset {label}");
        let (id, _) = nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some(name.as_str()))
            .unwrap_or_else(|| panic!("missing {name}"));
        draw(editor, settings, vec![action(Action::Click, *id, None)]);
    };

    click(&mut editor, true, "Character");
    click(&mut editor, true, "Camera rig");
    let nodes = draw(&mut editor, true, Vec::new())
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes;
    let (distance, _) = nodes
        .iter()
        .find(|(_, node)| {
            node.role() == Role::SpinButton
                && node.numeric_value() == Some(f64::from(legacy.camera.distance))
        })
        .expect("Camera rig Distance control");
    draw(
        &mut editor,
        true,
        vec![action(
            Action::SetValue,
            *distance,
            Some(ActionData::NumericValue(6.25)),
        )],
    );
    click(&mut editor, true, "Third person");
    click(&mut editor, true, "First person");
    assert_eq!(editor.editable_character_settings().unwrap(), legacy);
    click(&mut editor, true, "Apply character");
    let inherited = editor.editable_character_settings().unwrap();
    assert_eq!(
        inherited.camera.look.perspective,
        CameraPerspective::FirstPerson
    );
    assert_eq!(inherited.camera.distance, 6.25);
    assert!(inherited.first_person_camera.is_none());
    assert_eq!(play_camera(&mut editor)?, (0.0, true));

    click(&mut editor, false, "Gameplay Camera");
    let nodes = draw(&mut editor, false, Vec::new())
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes;
    let (capture, _) = nodes
        .iter()
        .find(|(_, node)| node.role() == Role::CheckBox && node.label() == Some("Capture pointer"))
        .expect("Gameplay Camera Capture pointer checkbox");
    draw(
        &mut editor,
        false,
        vec![action(Action::Click, *capture, None)],
    );
    let first = editor.editable_character_settings().unwrap();
    assert!(first.first_person_camera.is_some());
    assert_eq!(first.camera, inherited.camera);
    assert_eq!(play_camera(&mut editor)?, (0.0, false));

    click(&mut editor, false, "First person");
    click(&mut editor, false, "Third person");
    let third = editor.editable_character_settings().unwrap();
    let mut expected = first.clone();
    expected.camera.look.perspective = CameraPerspective::ThirdPerson;
    assert_eq!(third, expected);
    assert_eq!(play_camera(&mut editor)?, (6.25, true));
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.editable_character_settings().unwrap(), first);
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.editable_character_settings().unwrap(), inherited);
    editor.invoke_action(REDO, None)?;
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.editable_character_settings().unwrap(), third);
    edit_offset(&mut editor, "Pivot right offset", 1.25);
    edit_offset(&mut editor, "Pivot forward offset", -3.5);
    let mut shifted = third.clone();
    shifted.camera.look.pivot_offset = [1.25, -3.5];
    assert_eq!(editor.editable_character_settings().unwrap(), shifted);
    reset_offset(&mut editor, false, "Pivot right offset");
    assert_eq!(
        editor
            .editable_character_settings()
            .unwrap()
            .camera
            .look
            .pivot_offset,
        [0.0, -3.5]
    );
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.editable_character_settings().unwrap(), shifted);
    click(&mut editor, true, "Third person");
    click(&mut editor, true, "First person");
    let (id, pos) = offset_control(&mut editor, true, "Pivot forward offset");
    click_at(&mut editor, true, pos);
    draw(&mut editor, true, Vec::new());
    assert_eq!(
        context.memory(|m| m.focused().map(|id| id.accesskit_id())),
        Some(id)
    );
    draw(&mut editor, true, vec![egui::Event::Text("0.75".into())]);
    assert_eq!(editor.editable_character_settings().unwrap(), shifted);
    click(&mut editor, true, "Apply character");
    let mut eyes = shifted.clone();
    eyes.camera.look.perspective = CameraPerspective::FirstPerson;
    eyes.first_person_camera.as_mut().unwrap().pivot_offset = [0.0, 0.75];
    assert_eq!(editor.editable_character_settings().unwrap(), eyes);
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.editable_character_settings().unwrap(), shifted);
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.editable_character_settings().unwrap(), eyes);
    click(&mut editor, false, "First person");
    click(&mut editor, false, "Third person");
    let mut third = eyes.clone();
    third.camera.look.perspective = CameraPerspective::ThirdPerson;
    assert_eq!(editor.editable_character_settings().unwrap(), third);
    editor.save_project()?;
    drop(editor);

    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root.path(), None));
    editor.document = Some(document);
    assert_eq!(editor.editable_character_settings().unwrap(), third);
    assert_eq!(play_camera(&mut editor)?, (6.25, true));
    editor.create_player_rig(CameraPerspective::FirstPerson, Some(&third.actor))?;
    assert_eq!(editor.editable_character_settings().unwrap(), eyes);
    assert_eq!(play_camera(&mut editor)?, (0.0, false));
    Ok(())
}

fn camera_label_position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
    match shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            Some(text.visual_bounding_rect().center())
        }
        egui::Shape::Vec(shapes) => shapes
            .iter()
            .find_map(|shape| camera_label_position(shape, label)),
        _ => None,
    }
}

fn verify_animation(editor: &mut Editor, actor: &str, body: &str) -> Result<()> {
    let input = |key, pressed| Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 1,
        },
        control: Control::Keyboard(key),
        pressed,
        modifiers: Modifiers::default(),
    };
    let inspector_text = |editor: &mut Editor| {
        egui::Context::default()
            .run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(480.0, 360.0),
                    )),
                    ..Default::default()
                },
                |ui| editor.inspector_header(ui),
            )
            .shapes
            .into_iter()
            .filter_map(|row| match row.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    editor.change_play(play::Command::Start)?;
    editor.change_play(play::Command::Pause)?;
    editor.change_play(play::Command::Advance { ticks: 12 })?;
    editor.select_play_entity(Some(actor), false)?;
    assert!(
        inspector_text(editor)
            .iter()
            .any(|text| text == "Idle 100%")
    );
    editor.game_input_event(input(Key::W, true))?;
    editor.change_play(play::Command::Advance { ticks: 15 })?;
    editor.select_play_entity(Some(body), false)?;
    assert!(
        inspector_text(editor)
            .iter()
            .any(|text| text == "Walk 100%")
    );
    editor.game_input_event(input(Key::W, false))?;
    editor.game_input_event(input(Key::Space, true))?;
    editor.change_play(play::Command::Advance { ticks: 12 })?;
    assert!(
        inspector_text(editor)
            .iter()
            .any(|text| text == "Jump 100%")
    );
    editor.game_input_event(input(Key::Space, false))?;
    editor.change_play(play::Command::Advance { ticks: 17 })?;
    assert!(
        inspector_text(editor)
            .iter()
            .any(|text| text == "Fall 100%")
    );
    editor.change_play(play::Command::Advance { ticks: 20 })?;
    assert!(
        inspector_text(editor)
            .iter()
            .any(|text| text == "Idle 100%")
    );
    editor.invoke_action(FOLLOW_LIVE_SCENE, None)?;
    assert!(
        !inspector_text(editor)
            .iter()
            .any(|text| text == "Active animation")
    );
    editor.change_play(play::Command::Stop)?;
    Ok(())
}

#[test]
fn player_rig_reuses_an_existing_animated_actor_and_keeps_conflicting_assets() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let asset_dir = root.path().join("assets/anim");
    fs::create_dir_all(&asset_dir)?;
    let conflict = asset_dir.join("starter-player.zasset");
    fs::write(&conflict, b"User asset at the preferred location")?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root.path(), None));
    editor.document = Some(document);
    editor.invoke_action(THIRD_PERSON_RIG, None)?;
    assert_eq!(
        fs::read(&conflict)?,
        b"User asset at the preferred location"
    );
    assert!(asset_dir.join("starter-player-2.zasset").is_file());
    let actor = editor.entities.selected().unwrap().to_owned();
    let world = scene_entities(&editor.session, "level").unwrap();
    let entities = world.entities.clone();
    let original = world.character.as_ref().unwrap().clone();
    editor.apply_edit(EditCommand::SetCharacter {
        scene: "level".into(),
        character: None,
    })?;
    editor.create_player_rig(CameraPerspective::FirstPerson, Some(&actor))?;
    let world = scene_entities(&editor.session, "level").unwrap();
    let controller = world.character.as_ref().unwrap().clone();
    assert_eq!(world.entities, entities);
    assert_eq!(controller.camera_pivot, original.camera_pivot);
    assert_eq!(controller.first_person_body, original.first_person_body);
    assert_eq!(controller.locomotion, original.locomotion);
    assert_eq!(camera_distance(&mut editor)?, 0.0);
    editor.invoke_action(UNDO, None)?;
    let world = scene_entities(&editor.session, "level").unwrap();
    assert!(world.character.is_none());
    assert_eq!(world.entities, entities);
    editor.invoke_action(REDO, None)?;
    editor.save_project()?;
    let (_, reopened) = Document::load(&manifest)?;
    let world = scene_entities(&reopened, "level").unwrap();
    assert_eq!(world.entities, entities);
    assert_eq!(world.character.as_ref(), Some(&controller));
    assert_eq!(fs::read_dir(asset_dir)?.count(), 2);
    Ok(())
}

#[test]
fn player_rig_switch_preserves_actor_origin_and_visible_body() -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    fs::write(&manifest, PROJECT)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root.path(), None));
    editor.document = Some(document);
    editor.invoke_action(THIRD_PERSON_RIG, None)?;
    let mut original = editor.editable_character_settings().unwrap();
    original.camera_pivot = None;
    original.first_person_body = None;
    original.camera.target_height = 2.0;
    editor.apply_edit(EditCommand::SetCharacter {
        scene: "level".into(),
        character: Some(Box::new(original.clone())),
    })?;
    let entities = scene_entities(&editor.session, "level")
        .unwrap()
        .entities
        .clone();
    editor.create_player_rig(CameraPerspective::FirstPerson, Some(&original.actor))?;
    let mut expected = original.clone();
    expected.camera.look.perspective = CameraPerspective::FirstPerson;
    let world = scene_entities(&editor.session, "level").unwrap();
    assert_eq!(world.entities, entities);
    assert_eq!(world.character.as_ref(), Some(&expected));
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.editable_character_settings(), Some(original));
    Ok(())
}
