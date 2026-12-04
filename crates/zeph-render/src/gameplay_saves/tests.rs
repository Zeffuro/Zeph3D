use std::time::Duration;

use serde_json::{Value, json};
use zeph_gameplay::GameplayItem;
use zeph_rhi::Extent;
use zeph_ui::menu::Command;

use crate::{
    SceneRenderer,
    editing::{EditCommand, EditSession},
};

use super::*;

const ID: Uuid = Uuid::from_u128(0x33aab083_b35a_4d14_9c83_ec60c13e53d1);

fn settings() -> GameplaySaveSettings {
    GameplaySaveSettings {
        version: 3,
        slots: ["checkpoint", "backup"].map(str::to_owned).to_vec(),
        variables: ["collected", "score"].map(str::to_owned).to_vec(),
    }
}

fn manifest() -> Value {
    json!({
        "version":1,"title":"Save Game","default_scene":"first",
        "game_variables":{"collected":false,"score":1,"session":10},
        "scenes":[
            {"id":"first","title":"First","background":[0,0,0],
             "geometry":{"type":"entities","gameplay_values":{"score":100},"entities":[]}},
            {"id":"second","title":"Second","background":[0,0,0],
             "geometry":{"type":"entities","gameplay_values":{"score":200},"entities":[]}}
        ]
    })
}

fn configured() -> Value {
    let mut source = manifest();
    source["project_id"] = json!(ID);
    source["gameplay_saves"] = json!(settings());
    source
}

fn with_ui(mut source: Value, layer: &str, save_intent: Value) -> Value {
    source["scenes"][0]["runtime_ui"] = json!({
        "document":"ui/game-saves","font":"texture/canvas-font",
        "gameplay_actions":{
            "gameplay/collect":{"variable":"game/collected","action":{"type":"set","value":true}},
            "gameplay/score":{"variable":"game/score","action":{"type":"set","value":23}},
            "gameplay/session":{"variable":"game/session","action":{"type":"set","value":77}}
        },
        "gameplay_visibility":[{"widget":3,"variable":"game/collected","visible_when":true}]
    });
    source["runtime_ui_overrides"] = json!({
        "ui/game-saves":{"schema_version":3,"startup_layer":"pause","nodes":[
            {"id":1,"layer":"pause","text":"Collect","layout":{"size":[150,24]},
             "kind":{"type":"button","intent":{"action_list":{"actions":[
                 "gameplay/collect","gameplay/score","gameplay/session"
             ]}}}},
            {"id":2,"layer":layer,"text":"Save","layout":{"size":[150,24],"offset":[0,30]},
             "kind":{"type":"button","intent":save_intent}},
            {"id":3,"layer":"pause","kind":{"type":"label"},"text":"Collected",
             "layout":{"size":[150,24],"offset":[0,60]}}
        ]}
    });
    source
}

fn read_project(source: &Value) -> Result<Project> {
    Project::read_manifest(serde_json::to_vec(source)?.as_slice())
}

#[test]
fn gameplay_save_slots_restore_selected_values_after_scene_travel_and_restart() -> Result<()> {
    let project = read_project(&with_ui(
        configured(),
        "pause",
        json!({
            "host_action":{"id":"save_slot/save/checkpoint"}
        }),
    ))?;
    let root = tempfile::tempdir()?;
    let mut first = SceneRenderer::new(&project, 0)?;
    let size = Extent {
        width: 500,
        height: 300,
    };
    first.frame_at_current_pose(&project, size, Duration::ZERO)?;
    first.menu_mut().unwrap().command(Command::Activate)?;
    assert!(first.dispatch_gameplay_ui_actions()?);
    assert_eq!(first.gameplay_integer("game/score"), Some(23));
    first.apply_save_slot(&project, root.path(), SaveSlotAction::Save("checkpoint"))?;

    let mut second = SceneRenderer::new(&project, 1)?;
    second.continue_gameplay_from(&first);
    assert_eq!(second.gameplay_integer("game/score"), Some(23));
    assert_eq!(second.gameplay_integer("score"), Some(200));
    drop(first);
    drop(second);

    let mut restarted = SceneRenderer::new(&project, 0)?;
    assert_eq!(restarted.gameplay_integer("game/score"), Some(1));
    restarted.apply_save_slot(&project, root.path(), SaveSlotAction::Save("backup"))?;
    restarted.frame_at_current_pose(&project, size, Duration::ZERO)?;
    let label_visible = |scene: &SceneRenderer| {
        scene
            .menu()
            .unwrap()
            .ui()
            .items()
            .iter()
            .any(|item| item.id == 3)
    };
    assert!(!label_visible(&restarted));
    restarted.apply_save_slot(&project, root.path(), SaveSlotAction::Load("checkpoint"))?;
    assert!(label_visible(&restarted));
    assert_eq!(restarted.gameplay_integer("game/score"), Some(23));
    assert_eq!(restarted.gameplay_integer("game/session"), Some(10));
    assert_eq!(restarted.gameplay_integer("score"), Some(100));
    restarted.apply_save_slot(&project, root.path(), SaveSlotAction::Load("backup"))?;
    assert_eq!(restarted.gameplay_integer("game/score"), Some(1));
    assert!(!label_visible(&restarted));

    restarted.apply_save_slot(&project, root.path(), SaveSlotAction::Save("checkpoint"))?;
    let directory = root.path().join(ID.to_string());
    assert_eq!(
        fs::read(directory.join("checkpoint.json"))?,
        fs::read(directory.join("backup.json"))?
    );
    assert_eq!(fs::read_dir(directory)?.count(), 2);
    Ok(())
}

#[test]
fn gameplay_save_rejects_incompatible_slots_without_mutating_live_values() -> Result<()> {
    let project = read_project(&configured())?;
    let root = tempfile::tempdir()?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let load = SaveSlotAction::Load("checkpoint");
    assert!(scene.apply_save_slot(&project, root.path(), load).is_err());
    scene.apply_save_slot(&project, root.path(), SaveSlotAction::Save("checkpoint"))?;
    let path = root.path().join(ID.to_string()).join("checkpoint.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path)?)?;
    saved["variables"]["collected"]["value"] = json!(true);
    saved["variables"]["score"]["value"] = json!(23);
    let cases = [
        (
            "format_version",
            json!(0),
            "incompatible gameplay save version",
        ),
        ("version", json!(4), "incompatible gameplay save version"),
        (
            "project_id",
            json!(Uuid::nil()),
            "belongs to a different project",
        ),
        (
            "variables",
            json!({"collected":{"type":"toggle","value":true}}),
            "configured gameplay save variables",
        ),
        (
            "variables",
            json!({
                "collected":{"type":"toggle","value":true},
                "elsewhere":{"type":"integer","value":12}
            }),
            "configured gameplay save variables",
        ),
        (
            "variables",
            json!({
                "collected":{"type":"toggle","value":true},
                "score":{"type":"number","value":23}
            }),
            "incompatible game variable",
        ),
    ];
    let mut rejected = |bytes: &[u8], message: &str| -> Result<()> {
        fs::write(&path, bytes)?;
        let error = scene
            .apply_save_slot(&project, root.path(), load)
            .unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        let live = scene.gameplay_values().unwrap();
        assert_eq!(live["game/collected"], GameplayValue::Toggle(false));
        assert_eq!(live["game/score"], GameplayValue::Integer(1));
        assert_eq!(fs::read(&path)?, bytes);
        Ok(())
    };
    for (key, value, message) in cases {
        let mut invalid = saved.clone();
        invalid[key] = value;
        rejected(&serde_json::to_vec(&invalid)?, message)?;
    }
    let text = serde_json::to_string(&saved)?;
    let duplicate = text.replace(
        "\"variables\":{",
        "\"variables\":{\"collected\":{\"type\":\"toggle\",\"value\":false},",
    );
    rejected(duplicate.as_bytes(), "duplicate")?;
    let duplicate = text.replace(
        "\"format_version\":1",
        "\"format_version\":1,\"format_version\":1",
    );
    rejected(duplicate.as_bytes(), "duplicate")?;
    rejected(
        &text.as_bytes()[..text.len() - 1],
        "invalid gameplay save data",
    )?;
    File::create(&path)?.set_len(MAX_FILE_BYTES + 1)?;
    let error = scene
        .apply_save_slot(&project, root.path(), load)
        .unwrap_err();
    assert!(format!("{error:#}").contains("gameplay save is too large"));
    assert_eq!(scene.gameplay_integer("game/score"), Some(1));
    Ok(())
}

#[test]
fn gameplay_save_preserves_typed_values_and_cleans_a_failed_replacement() -> Result<()> {
    let mut source = configured();
    source["game_variables"]["reading"] = json!(0.0);
    source["game_variables"]["note"] = json!("");
    source["game_variables"]["inventory"] = json!({"items":[]});
    source["gameplay_saves"]["variables"] =
        json!(["collected", "score", "reading", "note", "inventory"]);
    let project = read_project(&source)?;
    let mut live = Runtime::default();
    live.set_scoped_gameplay_values(BTreeMap::new(), project.game_variables())?;
    let mut values = BTreeMap::from([
        ("collected".into(), GameplayValue::Toggle(true)),
        ("score".into(), GameplayValue::Integer(-30)),
        (
            "reading".into(),
            GameplayValue::Number(f64::from_bits(0x1234_5678_9abc_def0).try_into().unwrap()),
        ),
        ("note".into(), GameplayValue::Text("north ridge".into())),
        (
            "inventory".into(),
            GameplayValue::Items(
                vec![GameplayItem {
                    icon: None,
                    id: "beacon".into(),
                    label: "Beacon".into(),
                }]
                .try_into()
                .unwrap(),
            ),
        ),
    ]);
    live.restore_gameplay_variables(values.clone())?;
    let root = tempfile::tempdir()?;
    let directory = root.path().join(ID.to_string());
    let path = directory.join("checkpoint.json");
    fs::create_dir_all(&path)?;
    let marker = path.join("original");
    fs::write(&marker, "preserve")?;
    let save = SaveSlotAction::Save("checkpoint");
    assert!(apply(&mut live, &project, root.path(), save).is_err());
    assert_eq!(fs::read_to_string(&marker)?, "preserve");
    assert_eq!(fs::read_dir(&directory)?.count(), 1);
    fs::remove_file(&marker)?;
    fs::remove_dir(&path)?;
    apply(&mut live, &project, root.path(), save)?;

    let mut restarted = Runtime::default();
    restarted.set_scoped_gameplay_values(BTreeMap::new(), project.game_variables())?;
    apply(
        &mut restarted,
        &project,
        root.path(),
        SaveSlotAction::Load("checkpoint"),
    )?;
    let actual = restarted.gameplay_values().unwrap();
    for (name, value) in &values {
        assert_eq!(&actual[&format!("game/{name}")], value);
    }
    drop(actual);

    values.insert("score".into(), GameplayValue::Text("wrong type".into()));
    values.insert("collected".into(), GameplayValue::Toggle(false));
    assert!(restarted.restore_gameplay_variables(values).is_err());
    assert_eq!(restarted.gameplay_integer("game/score"), Some(-30));
    assert_eq!(
        restarted.gameplay_value("game/collected"),
        Some(GameplayValue::Toggle(true))
    );

    let saved = fs::read_to_string(&path)?;
    let duplicate = saved.replace("\"id\":\"beacon\"", "\"id\":\"beacon\",\"id\":\"beacon\"");
    fs::write(&path, duplicate)?;
    let error = apply(
        &mut restarted,
        &project,
        root.path(),
        SaveSlotAction::Load("checkpoint"),
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("duplicate field"));
    Ok(())
}

#[test]
fn gameplay_save_settings_validate_ui_and_share_undoable_project_identity() -> Result<()> {
    let source = manifest();
    let mut edit = EditSession::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
    let configure = EditCommand::SetGameplaySaves {
        settings: Some(settings()),
        project_id: ID,
    };
    let nvidia = zeph_streamline::Configuration {
        application_id: Some(42),
        ..Default::default()
    };
    let initial = edit.manifest_json()?;
    let start_revision = edit.revision();
    edit.begin_transaction()?;
    edit.preview_transaction([
        configure.clone(),
        EditCommand::SetNvidiaSettings {
            project_id: ID,
            configuration: Some(nvidia),
        },
    ])?;
    assert_eq!(edit.revision(), start_revision);
    assert!(edit.commit_transaction()?);
    assert!(edit.revision() != start_revision);
    let persisted = edit.manifest_json()?;
    let revision = edit.revision();
    edit.execute(configure)?;
    assert_eq!(edit.revision(), revision);
    edit.execute(EditCommand::Undo {})?;
    assert_eq!(edit.manifest_json()?, initial);
    edit.execute(EditCommand::Redo {})?;
    assert_eq!(edit.manifest_json()?, persisted);
    assert_eq!(edit.project().project_id(), Some(ID));
    assert_eq!(edit.project().nvidia(), Some(nvidia));
    assert_eq!(edit.project().gameplay_saves(), Some(&settings()));
    assert!(
        edit.execute(EditCommand::SetGameVariable {
            name: "score".into(),
            value: None
        })
        .is_err()
    );
    assert!(
        edit.execute(EditCommand::SetGameplaySaves {
            settings: Some(settings()),
            project_id: Uuid::from_u128(4)
        })
        .is_err()
    );
    assert_eq!(edit.manifest_json()?, persisted);

    let direct = json!({"host_action":{"id":"save_slot/load/checkpoint"}});
    let source = with_ui(configured(), "pause", direct.clone());
    let mut edit = EditSession::read_manifest(serde_json::to_vec(&source)?.as_slice())?;
    let before = edit.manifest_json()?;
    assert!(
        edit.execute(EditCommand::SetGameplaySaves {
            settings: None,
            project_id: ID
        })
        .is_err()
    );
    let mut changed = settings();
    changed.slots.remove(0);
    assert!(
        edit.execute(EditCommand::SetGameplaySaves {
            settings: Some(changed),
            project_id: ID
        })
        .is_err()
    );
    assert_eq!(edit.manifest_json()?, before);
    assert!(read_project(&with_ui(manifest(), "pause", direct.clone())).is_err());
    assert!(read_project(&with_ui(configured(), "hud", direct)).is_err());
    assert!(
        read_project(&with_ui(
            configured(),
            "pause",
            json!({"action_list":{
                "actions":["save_slot/load/checkpoint"]
            }})
        ))
        .is_err()
    );
    for action in [
        "save_slot/load/../score",
        "save_slot/save/lpt1",
        "save_slot/move/backup",
    ] {
        assert!(SaveSlotAction::from_id(action).is_none());
    }
    let title = Layer::named("title")?;
    assert_eq!(
        SaveSlotAction::active("save_slot/load/backup", title, title),
        Some(SaveSlotAction::Load("backup"))
    );
    assert!(SaveSlotAction::active("save_slot/load/backup", Layer::Pause, title).is_none());
    assert!(SaveSlotAction::active("save_slot/load/backup", Layer::Hud, Layer::Hud).is_none());
    Ok(())
}
