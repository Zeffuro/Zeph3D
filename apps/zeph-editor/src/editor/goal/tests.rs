use std::{fs, path::Path};

use serde_json::json;
use zeph_input::{Control, Device, DeviceKind, Event, Key, Modifiers, Router};
use zeph_render::{
    EntityVisual, GameplayValue, Project, SceneRenderer,
    action_replay::advance_replay_tick,
    components::{CHARACTER_BODY_2D_ID, CIRCLE_COLLIDER_2D_ID, TOP_DOWN_MOVEMENT_ID},
    editing::EntityPropertyEdit,
};
use zeph_ui::Intent;

use super::*;
use crate::editor::{
    Document,
    actions::{REDO, UNDO},
    character::rig::{FIRST_PERSON_RIG, THIRD_PERSON_RIG},
};

mod document;
mod heading;
mod popup;
mod visibility;

#[test]
fn goal_setup_completes_in_2d_and_3d_with_new_and_existing_huds() -> Result<()> {
    for existing_hud in [false, true] {
        run_goal(GoalCase::Sensor2d, existing_hud, None)?;
        run_goal(GoalCase::Posts, existing_hud, None)?;
    }
    Ok(())
}

#[test]
fn goal_setup_3d_can_create_a_cube_or_reuse_an_authored_cube_and_its_children() -> Result<()> {
    run_goal(GoalCase::Cube, false, None)?;
    run_goal(GoalCase::SelectedCube, true, None)
}

#[test]
fn goal_setup_offers_restart_when_the_existing_pause_control_is_unavailable() -> Result<()> {
    for (case, flag, ancestor, add_restart) in [
        (GoalCase::Sensor2d, "hidden", false, true),
        (GoalCase::Posts, "disabled", false, true),
        (GoalCase::Posts, "hidden", true, true),
        (GoalCase::Sensor2d, "disabled", true, false),
    ] {
        run_goal(
            case,
            true,
            Some(ExistingRestart {
                unavailable: Some((flag, ancestor)),
                add_restart,
            }),
        )?;
    }
    Ok(())
}

#[test]
fn goal_setup_does_not_promise_restart_when_hints_can_hide_it() -> Result<()> {
    for (case, ancestor) in [(GoalCase::Posts, false), (GoalCase::Sensor2d, true)] {
        for add_restart in [false, true] {
            run_goal(
                case,
                true,
                Some(ExistingRestart {
                    unavailable: Some(("visible_if", ancestor)),
                    add_restart,
                }),
            )?;
        }
    }
    Ok(())
}

#[test]
fn goal_setup_reuses_the_enabled_restart_in_a_pause_panel() -> Result<()> {
    run_goal(
        GoalCase::Sensor2d,
        true,
        Some(ExistingRestart {
            unavailable: None,
            add_restart: true,
        }),
    )
}

fn shared_goal_editor(root: &Path, scenes: usize) -> Result<Box<Editor>> {
    let manifest = root.join("project.json");
    install_goal_test_font(root)?;
    let mut source = json!({
        "version":1,"title":"Goals","default_scene":"level",
        "scenes":[{"id":"level","title":"Trail","projection":"perspective",
                   "background":[0,0,0],"geometry":{"type":"entities","entities":[]}}],
        "default_runtime_ui":{
            "document":"ui/shared","font":"texture/shaped-ui-font","shaped_font":true
        },
        "runtime_ui_overrides":{"ui/shared":{
            "schema_version":3,"startup_layer":"hud","nodes":[
                {"id":6,"layer":"hud","kind":{"type":"label"},"text":"Trail status"}
            ]
        }}
    });
    if scenes == 2 {
        let mut other = source["scenes"][0].clone();
        other["id"] = json!("garden");
        other["title"] = json!("Garden");
        source["scenes"].as_array_mut().unwrap().push(other);
    }
    fs::write(&manifest, serde_json::to_vec(&source)?)?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root, None));
    editor.document = Some(document);
    editor.invoke_action(FIRST_PERSON_RIG, None)?;
    Ok(editor)
}

#[test]
fn goal_setup_binds_the_scene_label_and_adds_restart_to_the_shared_default() -> Result<()> {
    for scenes in [1, 2] {
        let root = tempfile::tempdir()?;
        let manifest = root.path().join("project.json");
        let mut editor = shared_goal_editor(root.path(), scenes)?;
        let before = editor.session.manifest_json()?;
        editor.invoke_action(ADD_GOAL, None)?;
        let scene = &editor.session.project().scenes[0];
        assert_eq!(scene.runtime_ui_mode(), RuntimeUiMode::Inherit);
        let choices = editor.goal_ui_choices(scene);
        let scope = choices.restart_scope.as_deref().unwrap();
        assert!(scope.contains(if scenes == 2 {
            "2 scenes"
        } else {
            "Project Default UI"
        }));
        let mut setup = editor.goal_setup.take().unwrap();
        setup.label = Some(6);
        setup.restart = true;
        editor.apply_goal_setup(&setup)?;
        let after = editor.session.manifest_json()?;
        editor.invoke_action(UNDO, None)?;
        assert_eq!(editor.session.manifest_json()?, before);
        editor.invoke_action(REDO, None)?;
        assert_eq!(editor.session.manifest_json()?, after);
        editor.save_project()?;
        drop(editor);

        let project = Project::load_manifest(&manifest)?;
        let id = project.default_runtime_ui_id().unwrap();
        let hud = project.runtime_ui(id).unwrap();
        assert_eq!(hud.nodes.iter().filter(|node| is_restart(node)).count(), 1);
        assert_eq!(
            hud.nodes.iter().find(|node| node.id == 6).unwrap().text,
            "Trail status"
        );
        let level = &project.scenes[0];
        assert_eq!(level.runtime_ui_id(), Some(id));
        assert_eq!(level.runtime_ui_mode(), RuntimeUiMode::Override);
        assert_eq!(
            level.hud_gameplay_label(6).unwrap().variable,
            "finish_status"
        );
        assert_eq!(project.scenes.len(), scenes);
        if scenes == 2 {
            let other = &project.scenes[1];
            assert_eq!(other.runtime_ui_id(), Some(id));
            assert_eq!(other.runtime_ui_mode(), RuntimeUiMode::Inherit);
            assert!(!other.has_runtime_ui_override());
            assert!(other.hud_gameplay_label(6).is_none());
            assert!(other.entities().unwrap().gameplay_values.is_empty());
        }
    }
    Ok(())
}

struct ExistingRestart {
    unavailable: Option<(&'static str, bool)>,
    add_restart: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GoalCase {
    Sensor2d,
    Posts,
    Cube,
    SelectedCube,
}

fn run_goal(
    case: GoalCase,
    existing_hud: bool,
    existing_restart: Option<ExistingRestart>,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    install_goal_test_font(root.path())?;
    let two_d = case == GoalCase::Sensor2d;
    let mut geometry = if two_d {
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
    if case == GoalCase::SelectedCube {
        geometry["entities"].as_array_mut().unwrap().extend([
            json!({"id":"arch","name":"Exit","visual":{"type":"cube"},
                   "transform":{"translation":[0,0.8,-3],"scale":[0.9,0.8,0.4]}}),
            json!({"id":"sign","name":"Sign","parent":"arch","visual":{"type":"cube"},
                   "transform":{"translation":[0,1.5,0],"scale":[0.5,0.25,0.1]}}),
        ]);
    }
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
        if let Some(restart) = &existing_restart {
            let mut parent = json!({"id":8,"layer":"pause","kind":{"type":"panel"}});
            let intent = Intent::HostAction {
                id: AssetId::parse("scene/restart")?,
            };
            let mut button = json!({"id":9,"parent":8,"kind":{"type":"button","intent":intent},
                "text":"Existing Restart"});
            if let Some((flag, ancestor)) = restart.unavailable {
                let target = if ancestor { &mut parent } else { &mut button };
                target[flag] = if flag == "visible_if" {
                    json!("control_hints")
                } else {
                    json!(true)
                };
            }
            source["runtime_ui_overrides"]["ui/managed-hud"]["nodes"]
                .as_array_mut()
                .unwrap()
                .extend([parent, button]);
        }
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
    let original = editor.session.project().scenes[0]
        .entities()
        .unwrap()
        .entities
        .clone();
    let earlier_edits = editor.session.undo_history().count();
    let existing_branch = existing_restart.as_ref().map(|restart| {
        let project = editor.session.project();
        let scene = &project.scenes[0];
        assert_eq!(
            editor.goal_ui_choices(scene).restart == Restart::Available,
            restart.unavailable.is_none(),
            "existing Restart availability for {:?}",
            restart.unavailable,
        );
        project
            .runtime_ui(scene.runtime_ui_id().unwrap())
            .unwrap()
            .nodes
            .iter()
            .filter(|node| matches!(node.id, 8 | 9))
            .cloned()
            .collect::<Vec<_>>()
    });
    if case == GoalCase::SelectedCube {
        editor.refresh_entities(Some("arch"));
        editor.open_goal_setup(editor.entities.selected().map(str::to_owned))?;
    } else {
        editor.invoke_action(ADD_GOAL, None)?;
    }
    let mut setup = editor.goal_setup.take().context("missing goal setup")?;
    match case {
        GoalCase::Sensor2d => assert!(matches!(setup.appearance, Appearance::Cube)),
        GoalCase::Posts => assert!(matches!(setup.appearance, Appearance::Posts)),
        GoalCase::Cube => setup.appearance = Appearance::Cube,
        GoalCase::SelectedCube => assert_eq!(setup.marker.as_deref(), Some("arch")),
    }
    assert_eq!(editor.session.manifest_json()?, before);
    setup.label = existing_hud.then_some(6);
    setup.restart = existing_restart
        .as_ref()
        .map_or(existing_hud, |restart| restart.add_restart);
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
    check_goal_entities(world, &original, &goal, case, setup.position);
    let document_id = scene.runtime_ui_id().unwrap();
    let hud = project.runtime_ui(document_id).unwrap();
    assert!(hud.nodes.iter().any(is_restart));
    let offers_restart = existing_restart
        .as_ref()
        .is_none_or(|restart| restart.unavailable.is_none() || restart.add_restart);
    if let Some((restart, branch)) = existing_restart.as_ref().zip(existing_branch) {
        assert!(branch.iter().all(|node| hud.nodes.contains(node)));
        assert_eq!(
            hud.nodes.iter().filter(|node| is_restart(node)).count(),
            1 + usize::from(restart.unavailable.is_some() && restart.add_restart),
        );
    }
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
    let mut player = drive_toward_goal(&project, if two_d { Key::D } else { Key::W })?;
    assert_eq!(
        player.gameplay_values().unwrap()["finish_status"],
        GameplayValue::Text(
            if offers_restart {
                "Finished! Pause to restart"
            } else {
                "Finished!"
            }
            .into()
        ),
        "2D={two_d}, existing HUD={existing_hud}",
    );
    if let Some(restart) = existing_restart {
        use zeph_ui::menu::Command;
        let menu = player.menu_mut().unwrap();
        menu.enable_host_actions();
        if matches!(restart.unavailable, Some(("visible_if", _))) {
            let mut settings = menu.snapshot().saved;
            settings.control_hints = false;
            menu.use_replay_settings(settings)?;
        }
        menu.layout([960.0, 540.0], [0.0; 4])?;
        menu.command(Command::Pause)?;
        if offers_restart {
            let expected = hud
                .nodes
                .iter()
                .find(|node| is_restart(node) && (node.id == 9) == restart.unavailable.is_none())
                .unwrap()
                .id;
            assert_eq!(menu.snapshot().focus, Some(expected));
            assert!(menu.command(Command::Activate)?);
            assert_eq!(
                menu.drain_host_actions(),
                [(Layer::Pause, AssetId::parse("scene/restart")?)]
            );
        } else {
            assert_eq!(menu.snapshot().focus, None);
            assert!(menu.drain_host_actions().is_empty());
        }
    }
    if !two_d {
        let frame = player.character_snapshot().unwrap();
        assert_eq!(frame.locomotion.as_ref().unwrap().walk, "Walk");
        assert!(frame.locomotion.unwrap().walk_weight > 0.9);
    }
    Ok(())
}

fn check_goal_entities(
    world: &EntityScene,
    original: &[Entity],
    goal: &str,
    case: GoalCase,
    position: [f32; 3],
) {
    let entities = &world.entities;
    let marker = entities.iter().find(|entity| entity.id == goal).unwrap();
    let added = match case {
        GoalCase::SelectedCube => 0,
        GoalCase::Posts => 3,
        GoalCase::Cube | GoalCase::Sensor2d => 1,
    };
    assert_eq!(entities.len(), original.len() + added);
    for entity in original {
        if case == GoalCase::SelectedCube && entity.id == "arch" {
            assert_eq!(goal, entity.id);
            assert_eq!(marker.name, entity.name);
            assert_eq!(marker.visual, entity.visual);
            assert_eq!(marker.transform, entity.transform);
        } else {
            assert!(entities.contains(entity), "changed entity {}", entity.id);
        }
    }
    assert!(marker.parent.is_none());
    if case == GoalCase::Sensor2d {
        assert!(world.sensor_connections.contains_key(goal));
        assert!(marker.components.collider_2d().unwrap().sensor);
    } else {
        assert!(
            marker
                .components
                .box_trigger_3d()
                .unwrap()
                .scene_character_only
        );
        assert!(!world.has_character_collider(goal));
    }
    if case != GoalCase::SelectedCube {
        assert_eq!(marker.name, "Goal");
        assert_eq!(marker.transform.translation, position);
        assert_eq!(marker.transform.scale, [0.6, 0.7, 0.6]);
    }
    if case != GoalCase::Posts {
        assert_eq!(marker.visual, Some(EntityVisual::Cube));
        return;
    }
    assert!(marker.visual.is_none());
    for (name, x) in [("Left post", -1.0), ("Right post", 1.0)] {
        let post = entities
            .iter()
            .find(|entity| entity.parent.as_deref() == Some(goal) && entity.name == name)
            .unwrap();
        assert_eq!(post.visual, Some(EntityVisual::Cube));
        assert_eq!(post.transform.translation, [x, 0.0, 0.0]);
        assert_eq!(post.transform.scale, [0.09, 1.0, 0.09]);
        assert!(post.components.is_empty());
    }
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
