use std::{fs, path::Path};

use anyhow::Result;
use eframe::egui;
use serde_json::json;
use zeph_asset::AssetId;
use zeph_input::{Action, Control, Device, DeviceKind, Event, Key, Modifiers, PlayerActions};
use zeph_render::editing::{EditCommand, EditSession};
use zeph_ui::{Direction, menu::Command as MenuCommand};

use super::super::{Command, Editor, Session};
use crate::{
    editor::{
        actions::{FOLLOW_LIVE_SCENE, OPEN_LAST_PLAYED_SCENE, UNDO},
        profiler::LogLocation,
    },
    preview::tick_time,
};

mod position;
#[cfg(feature = "luau")]
mod spawned;

fn inspector_text(context: &egui::Context, editor: &mut Editor) -> Vec<String> {
    painted_text(context, |ui| editor.inspector_header(ui))
}

fn painted_text(context: &egui::Context, draw: impl FnMut(&mut egui::Ui)) -> Vec<String> {
    panel_frame(context, Vec::new(), draw)
        .shapes
        .into_iter()
        .filter_map(|clipped| match clipped.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

fn panel_frame(
    context: &egui::Context,
    events: Vec<egui::Event>,
    draw: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(480.0, 360.0),
            )),
            events,
            ..Default::default()
        },
        draw,
    )
}

#[test]
fn play_hierarchy_shows_resolved_hud_caption_after_fixed_steps_and_scene_changes() -> Result<()> {
    const AUTHORED: &str = "Authored finish caption";
    const READY: &str = "Walk to the finish marker";
    const FINISHED: &str = "Finished! Pause to restart";

    let folder = tempfile::tempdir()?;
    let font_asset = "assets/texture/shaped-ui-font.zasset";
    fs::create_dir_all(folder.path().join("assets/texture"))?;
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase")
            .join(font_asset),
        folder.path().join(font_asset),
    )?;
    let hud = json!({"document":"ui/finish","font":"texture/shaped-ui-font","shaped_font":true});
    let mut bound_hud = hud.clone();
    bound_hud["gameplay_labels"] = json!([{"widget":1,"variable":"finish_status","prefix":""}]);
    let manifest = json!({
        "version":1,"title":"Finish Caption","default_scene":"course",
        "runtime_ui_overrides":{"ui/finish":{
            "schema_version":3,"startup_layer":"hud","layers":[{"layer":"pause","focus":2}],
            "nodes":[
                {"id":1,"layer":"hud","kind":{"type":"label"},"text":AUTHORED},
                {"id":2,"layer":"pause","text":"Restart","navigation":{"down":3},
                    "kind":{"type":"button","intent":{"host_action":{"id":"scene/restart"}}}},
                {"id":3,"layer":"pause","text":"Next","navigation":{"up":2},
                    "kind":{"type":"button","intent":{"host_action":{"id":"scene/start/other"}}}}
            ]
        }},
        "scenes":[
            {"id":"course","title":"Course","background":[0,0,0],"projection":"orthographic",
                "runtime_ui":bound_hud,"geometry":{
                    "type":"entities","gameplay_values":{"finish_status":READY},
                    "entities":[
                        {"id":"actor","name":"Actor","components":[
                            {"type":"zeph/character-body-2d","version":1},
                            {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.2}},
                            {"type":"zeph/top-down-movement","version":1,"fields":{"speed":3.0}}
                        ]},
                        {"id":"goal","name":"Goal","transform":{"translation":[0.5,0,0]},
                            "components":[{"type":"zeph/circle-collider-2d","version":1,
                                "fields":{"radius":0.2,"sensor":true}}]}
                    ],
                    "sensor_connections":{"goal":[{"event":"entered","once":true,
                        "variable":"finish_status","action":{"type":"set","value":FINISHED}}]}
                }},
            {"id":"other","title":"Other","background":[0,0,0],"runtime_ui":hud,
                "geometry":{"type":"entities","entities":[]}}
        ]
    });
    fs::write(folder.path().join("project.json"), manifest.to_string())?;
    let session = EditSession::load(folder.path())?;
    let authored = session.manifest_json()?;
    let mut editor = Editor::from_session(session, folder.path(), None);
    let context = egui::Context::default();
    let assert_caption = |editor: &mut Editor, caption| {
        let rows = painted_text(&context, |ui| editor.play_hierarchy(ui));
        for text in [AUTHORED, READY, FINISHED] {
            assert_eq!(rows.contains(&text.to_owned()), text == caption, "{rows:?}");
        }
    };
    let finish = |editor: &mut Editor| -> Result<()> {
        editor.game_input_event(Event::Button {
            device: Device {
                kind: DeviceKind::Keyboard,
                id: 1,
            },
            control: Control::Keyboard(Key::D),
            pressed: true,
            modifiers: Modifiers::default(),
        })?;
        editor.change_play(Command::Advance { ticks: 12 })
    };

    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    assert_caption(&mut editor, READY);
    finish(&mut editor)?;
    assert_caption(&mut editor, FINISHED);
    editor.runtime_ui_command(MenuCommand::Pause)?;
    editor.runtime_ui_command(MenuCommand::Activate)?;
    assert_eq!(editor.play.session.as_ref().unwrap().tick, 0);
    assert_caption(&mut editor, READY);
    finish(&mut editor)?;
    assert_caption(&mut editor, FINISHED);

    editor.runtime_ui_command(MenuCommand::Pause)?;
    editor.runtime_ui_command(MenuCommand::Navigate {
        direction: Direction::Down,
    })?;
    editor.runtime_ui_command(MenuCommand::Activate)?;
    assert_eq!(editor.play.session.as_ref().unwrap().scene, 1);
    assert_caption(&mut editor, AUTHORED);
    editor.change_play(Command::Stop)?;
    assert_eq!(editor.session.manifest_json()?, authored);
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn play_hierarchy_keeps_same_named_entities_scoped_to_their_scene() -> Result<()> {
    zeph_showcase_game::register()?;
    let scene = |id: &str, state: &str| {
        json!({"id": id, "title": id, "background": [0, 0, 0], "geometry": {
            "type": "entities", "entities": [
                {"id": "shared", "name": state, "components": [{
                    "type": "zeph/behavior-state-machine", "version": 1,
                    "fields": {"initial": state, "states": [{"name": state}], "transitions": []}
                }, {"type": "showcase/countdown", "version": 2}]},
                {"id": "second", "name": "Second"},
                {"id": "marker", "name": "Inspect marker"}
            ]
        }})
    };
    let manifest = json!({"version": 1, "title": "Relay", "default_scene": "north",
        "scenes": [scene("north", "Listening"), scene("south", "Reporting")]});
    let folder = tempfile::tempdir()?;
    let document = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let original = document.manifest_json()?;
    let mut editor = Editor::from_session(document, folder.path(), None);
    assert!(editor.action_unavailable(FOLLOW_LIVE_SCENE).is_some());
    assert!(editor.action_unavailable(OPEN_LAST_PLAYED_SCENE).is_some());
    editor.apply_edit(EditCommand::RenameEntity {
        scene: "north".into(),
        entity: "second".into(),
        name: "Unsaved selection".into(),
    })?;
    let dirty = editor.session.manifest_json()?;
    let location = |scene: &str, entity: &str| LogLocation {
        scene: scene.to_owned(),
        entity: entity.to_owned(),
    };
    editor.select_console_entity(location("north", "second"))?;
    let tabs = editor.open_scene_tabs().to_vec();
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    assert_eq!(editor.inspected_hierarchy().selected(), Some("second"));
    editor.select_console_entity(location("north", "shared"))?;
    assert_eq!(editor.inspected_hierarchy().selected(), Some("shared"));
    assert_eq!(editor.authored_hierarchy().selected(), Some("second"));

    editor.install_play_session(Session::new(editor.session.project(), 1, None)?);
    editor.select_console_entity(location("south", "shared"))?;
    let play = editor.play.session.as_ref().unwrap();
    let id = editor.inspected_hierarchy().selected().unwrap();
    assert_eq!(
        play.renderer.behavior_machine_status(id).unwrap().0,
        "Reporting"
    );
    assert!(
        editor
            .select_console_entity(location("north", "shared"))
            .is_err()
    );
    editor.select_console_entity(location("south", "second"))?;
    editor.install_play_session(Session::new(editor.session.project(), 1, None)?);
    assert_eq!(editor.inspected_hierarchy().selected(), Some("second"));
    editor.select_console_entity(location("south", "shared"))?;
    let ctx = egui::Context::default();
    assert!(
        inspector_text(&ctx, &mut editor)
            .iter()
            .any(|text| text == "Reporting")
    );
    assert!(editor.action_unavailable(OPEN_LAST_PLAYED_SCENE).is_some());
    editor.invoke_action(FOLLOW_LIVE_SCENE, None)?;
    assert!(!editor.following_live_scene());
    let authored = inspector_text(&ctx, &mut editor);
    assert!(authored.iter().any(|text| text == "Unsaved selection"));
    assert!(authored.iter().any(|text| text == "Authored"));
    assert!(!authored.iter().any(|text| text == "Reporting"));

    let draw_hierarchy = |editor: &mut Editor, events| {
        panel_frame(&ctx, events, |ui| {
            editor.hierarchy(ui);
        })
    };
    let point = draw_hierarchy(&mut editor, Vec::new())
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == "Inspect marker" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("authored hierarchy marker row");
    let button = |pressed| egui::Event::PointerButton {
        pos: point,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    draw_hierarchy(
        &mut editor,
        vec![egui::Event::PointerMoved(point), button(true)],
    );
    draw_hierarchy(&mut editor, vec![button(false)]);
    let assert_authored_marker = |editor: &mut Editor| {
        let authored = inspector_text(&ctx, editor);
        assert!(authored.iter().any(|text| text == "Inspect marker"));
        assert!(authored.iter().any(|text| text == "Authored"));
        assert!(!authored.iter().any(|text| text == "Local position"));
        assert!(!authored.iter().any(|text| text == "Reporting"));
        assert!(
            painted_text(&ctx, |ui| editor.runtime_components_inspector(ui))
                .iter()
                .all(|text| text != "Runtime components")
        );
    };
    assert_authored_marker(&mut editor);

    editor.invoke_action(FOLLOW_LIVE_SCENE, None)?;
    assert!(editor.following_live_scene());
    assert_eq!(editor.inspected_hierarchy().selected(), Some("shared"));
    let live = inspector_text(&ctx, &mut editor);
    assert!(live.iter().any(|text| text == "Reporting"));
    assert!(live.iter().any(|text| text == "Live"));
    assert_eq!(live.last().map(String::as_str), Some("Authored"));
    let live_body = painted_text(&ctx, |ui| {
        ui.add_enabled_ui(false, |ui| editor.inspector(ui));
    });
    assert!(
        live_body.iter().any(|text| text == "Reporting"),
        "{live_body:?}"
    );
    assert!(
        painted_text(&ctx, |ui| editor.runtime_components_inspector(ui))
            .iter()
            .any(|text| text == "Runtime components")
    );

    editor.invoke_action(FOLLOW_LIVE_SCENE, None)?;
    assert!(!editor.following_live_scene());
    assert_authored_marker(&mut editor);
    editor.change_play(Command::Stop)?;

    assert_eq!(editor.selected, "north");
    assert_eq!(editor.entities.selected(), Some("second"));
    assert!(editor.play.authored_observation.is_none());
    assert_eq!(editor.open_scene_tabs(), tabs);
    assert!(editor.session.is_dirty());
    assert_eq!(editor.session.manifest_json()?, dirty);
    editor.invoke_action(OPEN_LAST_PLAYED_SCENE, None)?;
    assert_eq!(editor.selected, "south");
    assert!(editor.open_scene_tabs().iter().any(|id| id == "north"));
    assert!(editor.session.is_dirty());
    editor.invoke_action(UNDO, None)?;
    assert!(!editor.session.is_dirty());
    assert_eq!(editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn play_inspector_shows_direct_clips_on_a_converted_rig_body() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let asset = "assets/anim/gltf-signal-arm.zasset";
    fs::create_dir_all(folder.path().join("assets/anim"))?;
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase")
            .join(asset),
        folder.path().join(asset),
    )?;
    let manifest = json!({
        "version": 1, "title": "Signal Rig", "default_scene": "signals",
        "scenes": [{"id": "signals", "title": "Signals", "projection": "perspective",
            "background": [0, 0, 0], "geometry": {"type": "entities", "entities": [
                {"id": "actor", "name": "Controller", "transform": {"translation": [0, 1, 0]}},
                {"id": "signal-body", "name": "Signal Body", "parent": "actor",
                    "visual": {"type": "skinned", "asset": "anim/gltf-signal-arm",
                        "playback": {"clip": 1, "blend_to": 0, "blend_weight": 0.4,
                                     "speed": 0.5, "looping": false}}}
            ]}
        }]
    });
    fs::write(
        folder.path().join("project.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    let session = EditSession::load(folder.path())?;
    let mut editor = Editor::from_session(session, folder.path(), None);
    editor.create_player_rig(zeph_render::CameraPerspective::FirstPerson, Some("actor"))?;
    let revision = editor.session.revision();
    let authored = editor.session.manifest_json()?;
    let context = egui::Context::default();

    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    editor.select_play_entity(Some("signal-body"), false)?;
    position::assert_compact_inspector(&mut editor, &["Live", "Authored"]);
    let initial = inspector_text(&context, &mut editor);
    for text in [
        "Live",
        "Current clip",
        "Counter Signal (0.00 s)",
        "60%",
        "Blend clip",
        "Wide Sweep (0.00 s)",
        "40%",
        "Clip progress",
        "Blend clip progress",
    ] {
        assert!(
            initial.iter().any(|row| row == text),
            "missing {text:?}: {initial:?}"
        );
    }

    editor.change_play(Command::Advance { ticks: 12 })?;
    let advanced = inspector_text(&context, &mut editor);
    for text in ["Counter Signal (0.10 s)", "Wide Sweep (0.10 s)"] {
        assert!(
            advanced.iter().any(|row| row == text),
            "missing {text:?}: {advanced:?}"
        );
    }

    editor.invoke_action(FOLLOW_LIVE_SCENE, None)?;
    assert!(
        !inspector_text(&context, &mut editor)
            .iter()
            .any(|row| row == "Current clip")
    );
    editor.change_play(Command::Stop)?;
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.manifest_json()?, authored);
    Ok(())
}

#[test]
fn play_inspector_shows_clip_progress_and_only_the_selected_active_transition() -> Result<()> {
    let visual = json!({"type":"skinned", "asset":"anim/gltf-signal-arm"});
    let manifest = json!({
        "version": 1, "title": "Signals", "default_scene": "signals",
        "scenes": [{"id":"signals", "title":"Signals", "background":[0,0,0], "geometry": {
            "type":"entities", "entities": [
                {"id":"arm-a", "name":"Signal", "visual":visual, "components":[{
                    "type":"zeph/animation-state-machine", "version":1, "fields":{
                        "initial":"Standby", "inputs":{"armed": false, "power": 0.125},
                        "states":[
                            {"name":"Standby", "clip":"Wide Sweep", "looping":false,
                             "playback_speed":10000.0},
                            {"name":"Transmit", "clip":"Counter Signal", "looping":false}
                        ], "transitions":[{"from":"Standby", "to":"Transmit",
                            "when":{"type":"finished"}, "blend_seconds":0.2}]
                    }
                }]},
                {"id":"arm-b", "name":"Signal", "visual":visual, "components":[{
                    "type":"zeph/animation-state-machine", "version":1, "fields":{
                        "initial":"Listening", "states":[
                            {"name":"Listening", "clip":"Wide Sweep", "looping":true}
                        ], "transitions":[]
                    }
                }]}
            ]
        }}]
    });
    let folder = tempfile::tempdir()?;
    let assets = folder.path().join("assets/anim");
    fs::create_dir_all(&assets)?;
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase/assets/anim/gltf-signal-arm.zasset"),
        assets.join("gltf-signal-arm.zasset"),
    )?;
    fs::write(
        folder.path().join("project.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    let document = EditSession::load(folder.path())?;
    let clip_duration = document
        .project()
        .animation_asset(&AssetId::parse("anim/gltf-signal-arm")?)
        .unwrap()
        .clips()[1]
        .duration;
    let mut editor = Editor::from_session(document, folder.path(), None);
    let context = egui::Context::default();
    let header = |editor: &mut Editor| inspector_text(&context, editor);

    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    editor.select_play_entity(Some("arm-a"), false)?;
    let initial = header(&mut editor);
    assert!(initial.iter().any(|text| text == "Standby (0.00 s)"));
    assert!(initial.iter().any(|text| text == "Clip progress"));
    assert!(initial.iter().any(|text| text == "0%"));
    for text in ["Transition inputs", "armed", "Off", "power", "0.125"] {
        assert!(initial.iter().any(|row| row == text), "missing {text:?}");
    }
    assert_eq!(header(&mut editor), initial);
    assert!(!initial.iter().any(|text| text == "Active transition"));

    editor.change_play(Command::Step)?;
    let started = header(&mut editor);
    assert!(
        started
            .iter()
            .any(|text| text == "Standby to Transmit (0%)")
    );
    editor.change_play(Command::Advance { ticks: 6 })?;
    let blending = header(&mut editor);
    let expected_progress = format!("{:.0}%", 0.1 / clip_duration * 100.0);
    assert!(blending.iter().any(|text| text == "Transmit (0.10 s)"));
    assert!(blending.iter().any(|text| text == &expected_progress));
    assert!(
        blending
            .iter()
            .any(|text| text == "Standby to Transmit (50%)")
    );
    let frame = editor.inspect_play_frame(None)?;
    let report = frame["animation_state_machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|machine| machine["entity"] == "arm-a")
        .unwrap();
    assert_eq!(report["previous"], "Standby");
    assert!(report.get("clip_progress").is_none());
    assert!(report.get("inputs").is_none());

    editor.select_play_entity(Some("arm-b"), false)?;
    let other = header(&mut editor);
    assert!(other.iter().any(|text| text.starts_with("Listening (")));
    assert!(!other.iter().any(|text| text == "Active transition"));
    assert!(!other.iter().any(|text| text == "Transition inputs"));
    editor.select_play_entity(Some("arm-a"), false)?;
    editor.change_play(Command::Advance { ticks: 7 })?;
    let complete = header(&mut editor);
    assert!(complete.iter().any(|text| text.starts_with("Transmit (")));
    assert!(!complete.iter().any(|text| text == "Active transition"));

    editor.change_play(Command::Stop)?;
    editor.change_play(Command::Start)?;
    editor.select_play_entity(Some("arm-a"), false)?;
    let restarted = header(&mut editor);
    assert!(restarted.iter().any(|text| text == "Standby (0.00 s)"));
    assert!(restarted.iter().any(|text| text == "0.125"));
    assert!(!restarted.iter().any(|text| text == "Active transition"));
    assert!(!editor.session.is_dirty());
    Ok(())
}

#[test]
fn play_inspector_shows_only_the_selected_visuals_fixed_controller_inputs() -> Result<()> {
    let machine = |clip| {
        json!({"type":"zeph/animation-state-machine","version":1,"fields":{
            "initial":"Idle","states":[{"name":"Idle","clip":clip,"looping":true}]
        }})
    };
    let skin = json!({"type":"skinned", "asset":"anim/gltf-signal-arm"});
    let manifest = json!({"version":1,"title":"Controller inputs","default_scene":"room","scenes":[
        {"id":"room","title":"Room","background":[0,0,0],"geometry":{"type":"entities","entities":[
            {"id":"actor","name":"Actor"},
            {"id":"model","name":"Model","parent":"actor","visual":skin,"components":[machine("Wide Sweep")]},
            {"id":"prop","name":"Prop","visual":skin,"components":[machine("Wide Sweep")]},
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[5,0.2,5]}}
        ],"character":{"actor":"actor","colliders":[{"entity":"floor"}]}}},
        {"id":"board","title":"Board","background":[0,0,0],"projection":"orthographic",
         "geometry":{"type":"entities","entities":[
            {"id":"actor","name":"Actor","components":[
                {"type":"zeph/character-body-2d","version":1},
                {"type":"zeph/circle-collider-2d","version":1},
                {"type":"zeph/top-down-movement","version":1,"fields":{"speed":3.25}}
            ]},
            {"id":"model","name":"Model","parent":"actor","visual":{"type":"sprite","texture":"texture/checker","size":[0.5,0.6]},
             "components":[{"type":"zeph/sprite-animation","version":1,"fields":{
                 "initial":"Idle","clips":[{"name":"Idle","fps":12,"frames":[[0,0,1,1]]}]
             }},machine("Idle")]}
        ]}}
    ]});
    let folder = tempfile::tempdir()?;
    let showcase = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    for asset in [
        "assets/anim/gltf-signal-arm.zasset",
        "assets/texture/checker.zasset",
    ] {
        let destination = folder.path().join(asset);
        fs::create_dir_all(destination.parent().unwrap())?;
        fs::copy(showcase.join(asset), destination)?;
    }
    fs::write(folder.path().join("project.json"), manifest.to_string())?;
    let document = EditSession::load(folder.path())?;
    let mut editor = Editor::from_session(document, folder.path(), None);
    let context = egui::Context::default();
    let header = |editor: &mut Editor| inspector_text(&context, editor);

    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    editor.select_play_entity(Some("model"), false)?;
    assert!(
        !header(&mut editor)
            .iter()
            .any(|text| text == "Ground contact")
    );
    editor.change_play(Command::Step)?;
    let spatial = header(&mut editor);
    for label in [
        "Ground contact",
        "Grounded",
        "Horizontal speed",
        "Vertical speed",
    ] {
        assert!(spatial.iter().any(|text| text == label), "{spatial:?}");
    }
    assert_eq!(spatial.iter().filter(|text| *text == "0.00 m/s").count(), 2);
    let report = editor.inspect_play_frame(None)?;
    let model = report["animation_state_machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|machine| machine["entity"] == "model")
        .unwrap();
    assert!(model.get("controller").is_none());

    editor.select_play_entity(Some("prop"), false)?;
    let prop = header(&mut editor);
    assert!(prop.iter().any(|text| text.starts_with("Idle (")));
    assert!(
        !prop
            .iter()
            .any(|text| text == "Ground contact" || text.ends_with("speed"))
    );

    editor.install_play_session(Session::new(editor.session.project(), 1, None)?);
    editor.select_play_entity(Some("model"), false)?;
    let movement: PlayerActions =
        serde_json::from_value(json!({"held":[Action::MoveRight],"pressed":[],"released":[]}))?;
    let renderer = &mut editor.play.session.as_mut().unwrap().renderer;
    renderer.apply_input(&movement)?;
    renderer.advance_simulation(tick_time(1))?;
    let planar = header(&mut editor);
    for label in ["Movement speed", "3.25 units/s"] {
        assert!(planar.iter().any(|text| text == label), "{planar:?}");
    }
    assert!(
        !planar
            .iter()
            .any(|text| text == "Ground contact" || text == "Vertical speed")
    );
    assert!(!editor.session.is_dirty());
    Ok(())
}
