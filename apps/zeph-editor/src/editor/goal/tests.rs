use std::{fs, path::Path};

use serde_json::json;
use zeph_input::{Control, Device, DeviceKind, Event, Key, Modifiers, Router};
use zeph_render::{
    GameplayValue, Project, SceneRenderer,
    action_replay::advance_replay_tick,
    components::{CHARACTER_BODY_2D_ID, CIRCLE_COLLIDER_2D_ID, TOP_DOWN_MOVEMENT_ID},
    editing::EntityPropertyEdit,
};

use super::*;
use crate::editor::{
    Document,
    actions::{REDO, UNDO},
    character::rig::{FIRST_PERSON_RIG, THIRD_PERSON_RIG},
};

#[test]
fn goal_setup_completes_in_2d_and_3d_with_new_and_existing_huds() -> Result<()> {
    for (two_d, existing_hud) in [(true, false), (true, true), (false, false), (false, true)] {
        run_goal(two_d, existing_hud)?;
    }
    Ok(())
}

fn run_goal(two_d: bool, existing_hud: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    install_goal_test_font(root.path())?;
    let geometry = if two_d {
        json!({"type":"entities","entities":[{"id":"actor","name":"Actor","components":[
            {"type":"zeph/character-body-2d","version":1},
            {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.2}},
            {"type":"zeph/top-down-movement","version":1}
        ]}]})
    } else {
        json!({"type":"entities","entities":[
          {"id":"floor","name":"Floor","visual":{"type":"cube"},
           "transform":{"translation":[0,-1,0],"scale":[20,1,20]},
           "components":[{"type":"zeph/box-collider-3d","version":1}]}
        ]})
    };
    let projection = if two_d { "orthographic" } else { "perspective" };
    let mut source = json!({
        "version":1,"title":"Goals","default_scene":"level",
        "scenes":[{"id":"level","title":"Level","projection":projection,
                   "background":[0,0,0],"geometry":geometry}]
    });
    if existing_hud {
        source["scenes"][0]["runtime_ui"] = json!({
            "document":"ui/managed-hud","font":"texture/shaped-ui-font","shaped_font":true
        });
        source["runtime_ui_overrides"] = json!({"ui/managed-hud":{
            "schema_version":3,"startup_layer":"hud","nodes":[
              {"id":6,"layer":"hud","kind":{"type":"label"},"text":"Goal status"},
              {"id":7,"layer":"hud","kind":{"type":"label"},"text":"Existing HUD"}
            ]
        }});
    }
    fs::write(&manifest, serde_json::to_vec(&source)?)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root.path(), None));
    editor.document = Some(document);
    if !two_d {
        editor.invoke_action(
            if existing_hud {
                FIRST_PERSON_RIG
            } else {
                THIRD_PERSON_RIG
            },
            None,
        )?;
    }
    let before = editor.session.manifest_json()?;
    let earlier_edits = editor.session.undo_history().count();
    editor.invoke_action(ADD_GOAL, None)?;
    let mut setup = editor.goal_setup.take().context("missing goal setup")?;
    setup.label = existing_hud.then_some(6);
    setup.restart = existing_hud;
    editor.apply_goal_setup(&setup)?;
    let goal = editor.entities.selected().unwrap().to_owned();
    assert_eq!(editor.session.undo_history().count(), earlier_edits + 1);
    let after = editor.session.manifest_json()?;
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, before);
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.session.manifest_json()?, after);
    editor.save_project()?;
    drop(editor);

    let project = Project::load_manifest(&manifest)?;
    let scene = &project.scenes[0];
    let world = scene.entities().unwrap();
    let document_id = scene.runtime_ui_id().unwrap();
    let hud = project.runtime_ui(document_id).unwrap();
    assert!(hud.nodes.iter().any(is_restart));
    if existing_hud {
        assert_eq!(document_id.as_str(), "ui/managed-hud");
        assert!(
            hud.nodes
                .iter()
                .any(|node| node.id == 7 && node.text == "Existing HUD")
        );
        assert_eq!(
            scene.hud_gameplay_label(6).unwrap().variable,
            "finish_status"
        );
    } else {
        assert_eq!(document_id.as_str(), "ui/level-finish-ui");
        assert!(scene.hud_gameplay_label(2).is_some());
    }
    if two_d {
        assert!(world.sensor_connections.contains_key(&goal));
    } else {
        let marker = world
            .entities
            .iter()
            .find(|entity| entity.id == goal)
            .unwrap();
        assert!(
            marker
                .components
                .box_trigger_3d()
                .unwrap()
                .scene_character_only
        );
        assert!(!world.has_character_collider(&goal));
    }

    let player = drive_toward_goal(&project, if two_d { Key::D } else { Key::W })?;
    assert_eq!(
        player.gameplay_values().unwrap()["finish_status"],
        GameplayValue::Text("Finished! Pause to restart".into()),
        "2D={two_d}, existing HUD={existing_hud}",
    );
    if !two_d {
        let frame = player.character_snapshot().unwrap();
        assert_eq!(frame.locomotion.as_ref().unwrap().walk, "Walk");
        assert!(frame.locomotion.unwrap().walk_weight > 0.9);
    }
    Ok(())
}

#[test]
fn goal_setup_2d_requires_a_movable_character() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = parented_goal_editor(root.path())?;
    let before = editor.session.manifest_json()?;
    let remove = |component: &str| EntityPropertyEdit::ComponentPresence {
        component: component.into(),
        present: false,
    };
    let set = |component: &str, property: &str, value| EntityPropertyEdit::Component {
        component: component.into(),
        property: property.into(),
        value: Some(value),
    };
    for property in [
        set(CHARACTER_BODY_2D_ID, "enabled", ComponentValue::Bool(false)),
        remove(CHARACTER_BODY_2D_ID),
        remove(CIRCLE_COLLIDER_2D_ID),
        set(CIRCLE_COLLIDER_2D_ID, "sensor", ComponentValue::Bool(true)),
        set(TOP_DOWN_MOVEMENT_ID, "speed", ComponentValue::Number(0.0)),
    ] {
        editor.apply_edit(EditCommand::SetEntityProperty {
            scene: "level".into(),
            entities: vec!["actor".into()],
            property,
        })?;
        assert_eq!(editor.action_unavailable(ADD_GOAL), Some(NEEDS_2D_ACTOR));
        assert!(editor.invoke_action(ADD_GOAL, None).is_err());
        assert!(editor.open_goal_setup(Some("flag".into())).is_err());
        assert!(editor.goal_setup.is_none());

        editor.invoke_action(UNDO, None)?;
        assert_eq!(editor.session.manifest_json()?, before);
        assert_eq!(editor.action_unavailable(ADD_GOAL), None);
        editor.open_goal_setup(Some("flag".into()))?;
        let setup = editor.goal_setup.take().context("missing goal setup")?;
        assert_eq!(setup.marker.as_deref(), Some("flag"));
    }
    Ok(())
}

#[test]
fn goal_setup_2d_places_a_new_marker_ahead_of_the_parented_actor() -> Result<()> {
    let root = tempfile::tempdir()?;
    install_goal_test_font(root.path())?;
    let mut editor = parented_goal_editor(root.path())?;
    editor.invoke_action(ADD_GOAL, None)?;
    let setup = editor.goal_setup.take().context("missing goal setup")?;
    assert_eq!(setup.position, [13.0, 0.0, 1.0]);
    editor.apply_goal_setup(&setup)?;
    let goal = editor.entities.selected().unwrap();
    let project = editor.session.project();
    let world = project.scenes[0].entities().unwrap();
    let marker = world
        .entities
        .iter()
        .find(|entity| entity.id == goal)
        .unwrap();
    assert!(marker.parent.is_none());
    assert_eq!(marker.transform.translation, setup.position);

    let player = drive_toward_goal(project, Key::D)?;
    assert_eq!(
        player.gameplay_values().unwrap()["finish_status"],
        GameplayValue::Text("Finished! Pause to restart".into())
    );
    Ok(())
}

fn parented_goal_editor(root: &Path) -> Result<Box<Editor>> {
    let manifest = root.join("project.json");
    let source = json!({
        "version":1,"title":"Goals","default_scene":"level",
        "scenes":[{"id":"level","title":"Level","projection":"orthographic","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"group","name":"Group","transform":{"translation":[8,-4,1],"scale":[2,2,1]}},
                {"id":"movement-only","name":"Incomplete Actor","components":[
                    {"type":"zeph/top-down-movement","version":1}
                ]},
                {"id":"actor","name":"Actor","parent":"group","transform":{"translation":[1,2,0]},
                    "components":[
                        {"type":"zeph/character-body-2d","version":1},
                        {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.2}},
                        {"type":"zeph/top-down-movement","version":1,"fields":{"speed":3.4}}
                    ]},
                {"id":"crate","name":"Crate","transform":{"translation":[-20,0,0]},"components":[
                    {"type":"zeph/rigid-body-2d","version":1},
                    {"type":"zeph/box-collider-2d","version":1}
                ]},
                {"id":"flag","name":"Flag","transform":{"translation":[30,0,0]},"components":[
                    {"type":"zeph/box-collider-2d","version":1,"fields":{"sensor":true}}
                ]}
            ]}}]
    });
    fs::write(&manifest, serde_json::to_vec(&source)?)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root, None));
    editor.document = Some(document);
    Ok(editor)
}

fn install_goal_test_font(root: &Path) -> Result<()> {
    let font = "assets/texture/shaped-ui-font.zasset";
    fs::create_dir_all(root.join("assets/texture"))?;
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase")
            .join(font),
        root.join(font),
    )?;
    Ok(())
}

fn drive_toward_goal(project: &Project, key: Key) -> Result<SceneRenderer> {
    let mut player = SceneRenderer::new(project, 0)?;
    let mut router = Router::new(project.input_map())?;
    router.event(Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 1,
        },
        control: Control::Keyboard(key),
        pressed: true,
        modifiers: Modifiers::default(),
    })?;
    for tick in 0..90 {
        player.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut player, tick)?;
    }
    Ok(player)
}
