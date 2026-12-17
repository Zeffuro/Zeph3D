use std::{fs, path::Path};

use anyhow::{Context, Result};
use eframe::egui;
use serde_json::json;
use zeph_asset::AssetId;

use crate::editor::{Document, Editor, play::Command};

const BAD: &str = "return function(tick) if tick == 2 then error('stalled lift') end return {} end";
const FIXED: &str = "return function() return {{1,1,2,3}} end";

fn fixture(root: &Path) -> Result<Editor> {
    let dir = root.join("assets/script");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("lift.luau"), BAD)?;
    fs::write(
        dir.join("peer.luau"),
        "return function(tick) return {{1,tick,0,0}} end",
    )?;
    let actor = |name| {
        json!({"id":name,"name":name,"visual":{"type":"cube"},
        "components":[{"type":"zeph/luau-script","version":1,"fields":{"source":format!("script/{name}")}}]})
    };
    let scene = json!({"id":"workshop","title":"Workshop","background":[0,0,0],
    "projection":"orthographic",
    "geometry":{"type":"entities","entities":[actor("lift"),actor("peer"),
        {"id":"player","name":"Player","components":[
            {"type":"zeph/character-body-2d","version":1},
            {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.2}},
            {"type":"zeph/top-down-movement","version":1,"fields":{"speed":3.0}}
        ]}]}});
    let project = json!({"version":1,"title":"Trial","default_scene":"workshop","scenes":[scene]});
    fs::write(root.join("project.json"), serde_json::to_vec(&project)?)?;
    let (document, session) = Document::load(root)?;
    let mut editor = Editor::from_session(session, root, None);
    editor.document = Some(document);
    Ok(editor)
}

fn fail(editor: &mut Editor, command: Command) -> Result<()> {
    editor.change_play(command)?;
    editor.change_play(Command::Pause)?;
    editor.change_play(Command::Advance { ticks: 4 })?;
    let state = editor.play.state();
    assert_eq!(state["script_fault_count"], 1);
    let fault = &state["script_faults"][0];
    assert_eq!(fault["scene"], "workshop");
    assert_eq!(fault["source"], "script/lift");
    assert_eq!(fault["entity"], "lift");
    assert_eq!(fault["language"], "Luau");
    assert_eq!(fault["observed_tick"], 2);
    assert!(fault["message"].as_str().unwrap().contains("stalled lift"));
    Ok(())
}

fn position(editor: &Editor, name: &str) -> [f32; 3] {
    editor
        .play
        .session
        .as_ref()
        .unwrap()
        .renderer
        .runtime_local_translation(name)
        .unwrap()
}

#[test]
fn saved_source_restarts_a_faulted_session_only_on_request() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = fixture(root.path())?;
    let restart: Command = serde_json::from_value(json!({"operation":"restart_scripts"}))?;
    assert!(editor.change_play(restart).is_err());
    fail(&mut editor, Command::Start)?;
    let id = AssetId::parse("script/lift")?;
    editor.script_editor.open(&editor.assets, id.clone())?;
    editor.script_editor.documents[0].replace_text(FIXED.into(), None);
    let before = editor.play.state();
    assert!(
        editor
            .change_play(restart)
            .unwrap_err()
            .to_string()
            .contains("script/lift")
    );
    assert_eq!(before, editor.play.state());
    assert_eq!(editor.script_editor.documents[0].text, FIXED);
    assert_eq!(zeph_asset::load_script(root.path(), &id)?, BAD);
    editor.save_script_edits()?;
    editor.change_play(Command::Step)?;
    assert_eq!(position(&editor, "lift"), [0.; 3]);
    assert_eq!(position(&editor, "peer"), [5., 0., 0.]);
    assert_eq!(
        before["script_faults"],
        editor.play.state()["script_faults"]
    );
    editor.change_play(restart)?;
    let fresh = editor.play.state();
    assert_eq!(fresh["mode"], "paused");
    assert_eq!(fresh["tick"], 0);
    assert_eq!(fresh["script_faults"], json!([]));
    assert!(editor.change_play(restart).is_err());
    editor.change_play(Command::Advance { ticks: 4 })?;
    assert_eq!(position(&editor, "lift"), [1., 2., 3.]);
    assert_eq!(position(&editor, "peer"), [4., 0., 0.]);
    assert!(!editor.play.has_script_faults());
    editor.change_play(Command::Stop)?;
    assert_eq!(editor.play.state()["script_fault_count"], 0);
    Ok(())
}

#[test]
fn failed_reload_keeps_live_state_and_a_later_retry_can_run() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = fixture(root.path())?;
    fail(&mut editor, Command::Start)?;
    let file = root.path().join("assets/script/lift.luau");
    for invalid in ["return function(", "return false"] {
        fs::write(&file, invalid)?;
        let before = editor.play.state();
        assert!(editor.change_play(Command::RestartScripts).is_err());
        assert_eq!(editor.play.state(), before);
        let old = position(&editor, "peer");
        editor.change_play(Command::Step)?;
        assert!(position(&editor, "peer")[0] > old[0]);
    }
    fs::write(file, FIXED)?;
    editor.change_play(Command::Resume)?;
    editor.change_play(Command::RestartScripts)?;
    assert_eq!(editor.play.state()["mode"], "playing");
    assert_eq!(editor.play.state()["tick"], 0);
    editor.change_play(Command::Pause)?;
    editor.change_play(Command::Step)?;
    assert_eq!(position(&editor, "lift"), [1., 2., 3.]);
    Ok(())
}

#[test]
fn recovery_never_drops_a_recording_or_pending_positions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = fixture(root.path())?;
    fail(&mut editor, Command::StartRecording)?;
    assert!(
        editor
            .change_play(Command::RestartScripts)
            .unwrap_err()
            .to_string()
            .contains("recording")
    );
    assert_eq!(editor.play.state()["recording"], true);
    editor.change_play(Command::Step)?;
    editor.change_play(Command::Stop)?;
    assert!(!editor.play.state()["last_recording"].is_null());
    fail(&mut editor, Command::Start)?;
    editor.open_play_position_dialog()?;
    let before = editor.play.state();
    assert!(
        editor
            .change_play(Command::RestartScripts)
            .unwrap_err()
            .to_string()
            .contains("pending edit")
    );
    assert_eq!(editor.play.state(), before);
    Ok(())
}

#[test]
fn spawned_fault_remains_diagnosable_after_despawn_in_the_same_advance() -> Result<()> {
    check_spawned_fault(5)
}

#[test]
fn spawned_fault_on_the_retirement_tick_keeps_its_source() -> Result<()> {
    check_spawned_fault(2)
}

fn check_spawned_fault(retirement_tick: u32) -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("assets/script");
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("badge.luau"),
        "return function() error('missing pickup') end",
    )?;
    fs::write(
        dir.join("spawn.luau"),
        r#"--!strict
--@property {"name":"pickup","type":"prefab","default":null}
local item
return function(tick)
    if tick == 1 then
        item = assert(world.spawn(script.pickup, {x=0,y=0,z=0}))
    elseif tick == RETIRE then
        assert(world.despawn(item))
    end
    return {}
end"#
            .replace("RETIRE", &retirement_tick.to_string()),
    )?;
    let project = json!({
        "version":1,"title":"Pickups","default_scene":"room",
        "prefabs":{"pickup":{"version":1,"entities":[
            {"id":"badge","name":"Badge","visual":{"type":"cube"},"components":[
                {"type":"zeph/luau-script","version":1,"fields":{"source":"script/badge"}}]}
        ]}},
        "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"launcher","name":"Launcher","components":[
                {"type":"zeph/luau-script","version":1,"fields":{"source":"script/spawn",
                    "script_property/script/spawn/pickup":{"type":"prefab","value":"pickup"}}}
            ]}]}}]
    });
    fs::write(
        root.path().join("project.json"),
        serde_json::to_vec(&project)?,
    )?;
    let (document, session) = Document::load(root.path())?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    editor.change_play(Command::Advance { ticks: 8 })?;
    assert!(
        editor
            .play
            .session
            .as_ref()
            .unwrap()
            .renderer
            .entity_script_faults()
            .next()
            .is_none()
    );
    let state = editor.play.state();
    assert_eq!(state["script_fault_count"], 1);
    let report = &state["script_faults"][0];
    assert_eq!(report["source"], "script/badge");
    assert_eq!(report["observed_tick"], 2);
    assert!(
        report["message"]
            .as_str()
            .unwrap()
            .contains("missing pickup")
    );
    fs::write(dir.join("badge.luau"), FIXED)?;
    editor.change_play(Command::RestartScripts)?;
    editor.change_play(Command::Advance { ticks: 8 })?;
    assert!(!editor.play.has_script_faults());
    Ok(())
}

#[test]
fn scripts_panel_restart_button_reads_the_saved_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = fixture(root.path())?;
    fail(&mut editor, Command::Start)?;
    let id = AssetId::parse("script/lift")?;
    editor.script_editor.open(&editor.assets, id)?;
    editor.script_editor.documents[0].replace_text(FIXED.into(), None);
    editor.save_script_edits()?;
    let ctx = egui::Context::default();
    let mut draw = |events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(460., 440.),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.script_editor_panel(ui),
        )
    };
    draw(vec![]);
    let output = draw(vec![]);
    let point = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Restart Play" => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .context("Restart Play missing from Scripts")?;
    let button = |pressed| egui::Event::PointerButton {
        pos: point,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Default::default(),
    };
    draw(vec![
        egui::Event::PointerMoved(point),
        button(true),
        button(false),
    ]);
    assert_eq!(editor.play.state()["tick"], 0);
    editor.change_play(Command::Step)?;
    assert_eq!(position(&editor, "lift"), [1., 2., 3.]);
    Ok(())
}
