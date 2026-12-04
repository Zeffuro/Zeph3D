use std::{path::Path, time::Duration};

use anyhow::Result;
use serde_json::{Value, json};
use zeph_input::{Action, Key, PlayerActions, Router};
use zeph_rhi::Extent;
use zeph_ui::menu::Command as MenuCommand;

use crate::{
    GameplayValue, Project, SceneRenderer,
    action_replay::{Recorder, Recording, advance_replay_tick},
};

fn component(fields: Value) -> Value {
    json!({"type":"zeph/behavior-state-machine","version":1,"fields":fields})
}

fn manifest(geometry: Value) -> Value {
    json!({"version":1,"title":"Behavior","default_scene":"main","scenes":[
        {"id":"main","title":"Main","background":[0,0,0],"geometry":geometry}
    ]})
}

fn load(manifest: &Value) -> Result<Project> {
    Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
}

fn status(play: &SceneRenderer, entity: &str, state: &str, ticks: u32) {
    assert_eq!(
        play.behavior_machine_status(entity),
        Some((state.to_owned(), ticks))
    );
}

fn translation(play: &SceneRenderer, entity: &str) -> [f32; 3] {
    play.authored_translations()
        .find(|(id, _)| *id == entity)
        .unwrap()
        .1
}

#[test]
fn pointer_area_uses_hierarchy_depth_and_replaces_its_own_visual_coverage() -> Result<()> {
    check_pointer_area_camera("perspective", false)?;
    check_pointer_area_camera("orthographic", false)?;
    check_pointer_area_camera("orthographic", true)
}

fn check_pointer_area_camera(projection: &str, with_ui: bool) -> Result<()> {
    let behavior = component(json!({
        "initial":"Ready","states":[{"name":"Ready"},{"name":"Over"}],
        "transitions":[{"from":"Ready","to":"Over","when":{"type":"pointer_over_visual"}},
                       {"from":"Over","to":"Ready","when":{"type":"pointer_outside_visual"}}]
    }));
    let area = |width: f32, height: f32, planar| {
        json!({
            "type":"zeph/pointer-area","version":1,"fields":{"width":width,"height":height,"planar":planar}
        })
    };
    let mut source = manifest(json!({"type":"entities","entities":[
        {"id":"parent","name":"Parent","transform":{"translation":[-0.8,0.0,0.0]}},
        {"id":"box","name":"Box Hotspot","parent":"parent","components":[area(1.5, 0.6, false), behavior.clone()]},
        {"id":"rect","name":"Rectangular Hotspot","parent":"parent","transform":{"translation":[0,-1.25,0]},
         "components":[area(0.5, 0.4, true), behavior.clone()]},
        {"id":"cover","name":"Cover","visual":{"type":"cube"},
         "transform":{"translation":[-0.35,0,0.7],"scale":[0.25,0.6,0.12]}},
        {"id":"button","name":"Button","visual":{"type":"cube"},"transform":{"translation":[0.9,0,0]},
         "components":[area(0.22, 0.4, true), behavior]}
    ]}));
    source["scenes"][0]["cameras"] = json!({"play":"front","views":[
        {"id":"front","name":"Front","pose":{
            "target":[0,0,0],"yaw":0,"pitch":0,"distance":4,"projection":projection,
            "orthographic_depth":0,"fov_y_degrees":50,"orthographic_height":4
        }}
    ]});
    let extent = Extent {
        width: 640,
        height: 480,
    };
    let project = if with_ui {
        source["scenes"][0]["runtime_ui"] =
            json!({"document":"ui/workshop","font":"texture/canvas-font"});
        let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        Project::read_with_assets(&assets, serde_json::to_vec(&source)?.as_slice())?
    } else {
        load(&source)?
    };
    let mut play = SceneRenderer::new(&project, 0)?;
    let menu_dimensions = [extent.width as f32, extent.height as f32];
    if let Some(menu) = play.menu_mut() {
        menu.layout(menu_dimensions, [0.0; 4])?;
    }
    let mut recorder = Recorder::live(&project, &play, 0)?;
    play.frame_at_current_pose(&project, extent, Duration::ZERO)?;
    let view = play.authored_pick_frame(extent).unwrap().view();
    let box_center = view.project([-1.0, 0.0, 0.0]).unwrap();
    let blocked = view.project([-0.35, 0.0, 0.7]).unwrap();
    let rect = view.project([-0.8, -1.25, 0.0]).unwrap();
    let button = view.project([0.9, 0.0, 0.0]).unwrap();
    let button_art_only = view.project([1.18, 0.0, 0.5]).unwrap();
    assert_eq!(
        play.authored_pick_frame(extent)
            .unwrap()
            .pick(button_art_only),
        Some("button")
    );
    assert_eq!(
        play.authored_pick_frame(extent).unwrap().pick(blocked),
        Some("cover"),
        "{projection}"
    );

    for (tick, (point, expected)) in [
        (box_center, Some("box")),
        (blocked, None),
        (rect, Some("rect")),
        (button, Some("button")),
        (button_art_only, None),
    ]
    .into_iter()
    .enumerate()
    {
        play.update_visual_pointer(extent, Some(point));
        advance_replay_tick(&mut play, tick as u32)?;
        recorder.live_scene_step(Default::default(), &play)?;
        for id in ["rect", "box", "button"] {
            let state = play.behavior_machine_status(id).unwrap().0;
            assert_eq!(
                state,
                if expected == Some(id) {
                    "Over"
                } else {
                    "Ready"
                },
                "{projection}, HUD={with_ui}, {tick}: {id}"
            );
        }
    }
    let tape = recorder.finish().encode()?;
    let mut replay = SceneRenderer::new(&project, 0)?;
    Recording::parse(&tape)?.run(&project, 0, &mut replay, menu_dimensions)?;
    for id in ["rect", "box", "button"] {
        assert_eq!(
            play.behavior_machine_status(id),
            replay.behavior_machine_status(id)
        );
    }
    Ok(())
}

#[test]
fn behavior_visual_pointer_uses_shared_graphs_cutout_depth_and_ui_at_fixed_ticks() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let extent = Extent {
        width: 640,
        height: 480,
    };
    let mut source = manifest(json!({"type":"entities","entities":[
        {"id":"target","name":"Board","visual":{"type":"sprite","texture":"texture/checker","size":[3,3]},
         "components":[{"type":"zeph/behavior-state-machine","version":1,"fields":{
             "graph":"behavior-graph/notice","variables":{"label":"game/label"}
         }}]},
        {"id":"occluder","name":"Ring","transform":{"translation":[0,0,0.5]},
         "visual":{"type":"sprite","texture":"texture/signal-ring","size":[2,2]}}
    ]}));
    source["game_variables"] = json!({"label":"Ready"});
    source["behavior_graphs"] = json!({"behavior-graph/notice":{
        "initial":"Ready","state_variable":"label","states":[{"name":"Ready"},{"name":"Reading"}],
        "transitions":[
            {"from":"Ready","to":"Reading","when":{"type":"pointer_over_visual"}},
            {"from":"Reading","to":"Ready","when":{"type":"pointer_outside_visual"}}
        ]
    }});
    source["scenes"][0]["runtime_ui"] =
        json!({"document":"ui/workshop","font":"texture/canvas-font"});
    source["scenes"][0]["cameras"] = json!({"play":"front","views":[
        {"id":"front","name":"Front","pose":{
            "target":[0,0,0],"yaw":0,"pitch":0,"distance":4,"projection":"perspective",
            "orthographic_depth":0,"fov_y_degrees":44
        }}
    ]});
    let project = Project::read_with_assets(&root, serde_json::to_vec(&source)?.as_slice())?;
    assert!(!SceneRenderer::authored(&project, 0)?.uses_visual_pointer());
    let mut play = SceneRenderer::new(&project, 0)?;
    assert!(play.uses_visual_pointer() && !play.uses_pointer_outlines());
    play.frame_at_current_pose(&project, extent, Duration::ZERO)?;
    let pick = play.authored_pick_frame(extent).unwrap();
    let hole = pick.view().project([0.0, 0.0, 0.5]).unwrap();
    let rim = pick.view().project([0.62, 0.0, 0.5]).unwrap();
    let original = translation(&play, "target");
    play.update_visual_pointer(extent, Some(hole));
    status(&play, "target", "Ready", 0);
    advance_replay_tick(&mut play, 0)?;
    status(&play, "target", "Reading", 0);
    assert_eq!(
        play.gameplay_values().unwrap()["game/label"],
        GameplayValue::Text("Reading".into())
    );

    play.frame_at_current_pose(&project, extent, Duration::from_millis(17))?;
    play.update_visual_pointer(extent, Some(hole));
    advance_replay_tick(&mut play, 1)?;
    status(&play, "target", "Reading", 1);
    play.update_visual_pointer(extent, Some(rim));
    advance_replay_tick(&mut play, 2)?;
    status(&play, "target", "Ready", 0);

    play.update_visual_pointer(extent, Some(hole));
    advance_replay_tick(&mut play, 3)?;
    status(&play, "target", "Reading", 0);
    play.menu_mut().unwrap().command(MenuCommand::Pause)?;
    play.update_visual_pointer(extent, Some(hole));
    play.menu_mut().unwrap().command(MenuCommand::Back)?;
    advance_replay_tick(&mut play, 4)?;
    status(&play, "target", "Ready", 0);
    assert_eq!(translation(&play, "target"), original);
    assert_eq!(translation(&play, "occluder"), [0.0, 0.0, 0.5]);
    Ok(())
}

#[test]
fn behavior_visual_pointer_resamples_a_stationary_cursor_after_an_occluder_moves() -> Result<()> {
    let target = component(json!({
        "initial":"Ready","states":[{"name":"Ready"},{"name":"Over"}],
        "transitions":[{"from":"Ready","to":"Over","when":{"type":"pointer_over_visual"}},
                       {"from":"Over","to":"Ready","when":{"type":"pointer_outside_visual"}}]
    }));
    let moving = component(json!({
        "initial":"Wait","states":[{"name":"Wait"},{"name":"Move","motion":{
            "type":"move_to","offset":[3,0,0],"speed":300.0
        }}],
        "transitions":[{"from":"Wait","to":"Move","when":{"type":"after_ticks","ticks":1}}]
    }));
    let mut source = manifest(json!({"type":"entities","entities":[
        {"id":"source","name":"Source cube","visual":{"type":"cube"},"transform":{"translation":[10,0,0]}},
        {"id":"target","name":"Target","components":[target,{
            "type":"zeph/shared-visual","version":2,"fields":{"source_entity":"source"}
        }]},
        {"id":"occluder","name":"Occluder","visual":{"type":"cube"},
         "transform":{"translation":[0,0,1.2]},"components":[moving]}
    ]}));
    source["scenes"][0]["cameras"] = json!({"play":"front","views":[
        {"id":"front","name":"Front","pose":{
            "target":[0,0,0],"yaw":0,"pitch":0,"distance":4,"projection":"perspective",
            "orthographic_depth":0,"fov_y_degrees":44
        }}
    ]});
    let extent = Extent {
        width: 400,
        height: 320,
    };
    let project = load(&source)?;
    let mut play = SceneRenderer::new(&project, 0)?;
    play.frame_at_current_pose(&project, extent, Duration::ZERO)?;
    let point = play
        .authored_pick_frame(extent)
        .unwrap()
        .view()
        .project([0.0; 3])
        .unwrap();
    play.update_visual_pointer(extent, Some(point));
    advance_replay_tick(&mut play, 0)?;
    status(&play, "target", "Ready", 1);
    play.frame_at_current_pose(&project, extent, Duration::from_millis(17))?;
    play.update_visual_pointer(extent, Some(point));
    advance_replay_tick(&mut play, 1)?;
    status(&play, "target", "Over", 0);
    play.update_visual_pointer(extent, None);
    advance_replay_tick(&mut play, 2)?;
    status(&play, "target", "Ready", 0);
    assert_eq!(translation(&play, "target"), [0.0; 3]);
    Ok(())
}

#[test]
fn behavior_inputs_timers_and_entry_writes_use_one_snapshot_per_tick() -> Result<()> {
    let main = component(json!({
        "initial":"Ready","state_variable":"game/phase",
        "states":[{"name":"Ready"},{"name":"Travel",
            "motion":{"type":"move_to","offset":[2,0,0],"speed":60},
            "on_enter":[{"variable":"started","value":true}]},{"name":"Fallback"}],
        "transitions":[
            {"from":"Ready","to":"Travel","when":{"type":"pressed","action":"interact"},
             "also":[{"type":"equals","variable":"game/enabled","value":true}]},
            {"from":"Ready","to":"Fallback","when":{"type":"pressed","action":"interact"}},
            {"from":"Travel","to":"Ready","when":{"type":"after_ticks","ticks":2}}
        ]
    }));
    let watch = component(json!({
        "initial":"Waiting","states":[{"name":"Waiting"},{"name":"Observed"}],
        "transitions":[{"from":"Waiting","to":"Observed",
            "when":{"type":"equals","variable":"started","value":true}}]
    }));
    let mut source = manifest(json!({
        "type":"entities","gameplay_values":{"started":false},
        "entities":[
            {"id":"a","name":"A","transform":{"translation":[9,1,0]},"components":[main]},
            {"id":"b","name":"B","components":[watch]}
        ]
    }));
    source["game_variables"] = json!({"enabled":true,"phase":"Default"});
    let project = load(&source)?;
    assert!(project.scene_supports_replay(0));
    let authored = SceneRenderer::authored(&project, 0)?;
    assert!(authored.behavior_machine_status("a").is_none());
    assert_eq!(
        authored.gameplay_values().unwrap()["game/phase"],
        GameplayValue::Text("Default".into())
    );

    let mut play = SceneRenderer::new(&project, 0)?;
    assert!(play.requires_input_tick_simulation());
    status(&play, "a", "Ready", 0);
    assert_eq!(
        play.gameplay_values().unwrap()["game/phase"],
        GameplayValue::Text("Ready".into())
    );
    let press: PlayerActions = serde_json::from_value(json!({
        "held":[],"pressed":[Action::Interact],"released":[]
    }))?;
    play.apply_input(&press)?;
    play.advance_simulation(Duration::ZERO)?;
    status(&play, "a", "Ready", 0);
    advance_replay_tick(&mut play, 0)?;
    status(&play, "a", "Travel", 0);
    status(&play, "b", "Waiting", 1);
    assert_eq!(translation(&play, "a"), [10.0, 1.0, 0.0]);
    assert_eq!(
        play.gameplay_values().unwrap()["started"],
        GameplayValue::Toggle(true)
    );

    let mut restarted = SceneRenderer::new(&project, 0)?;
    restarted.continue_gameplay_from(&play);
    status(&restarted, "a", "Ready", 0);
    assert_eq!(
        restarted.gameplay_values().unwrap()["game/phase"],
        GameplayValue::Text("Ready".into())
    );
    assert_eq!(translation(&restarted, "a"), [9.0, 1.0, 0.0]);
    assert_eq!(
        restarted.gameplay_values().unwrap()["started"],
        GameplayValue::Toggle(false)
    );

    advance_replay_tick(&mut play, 1)?;
    status(&play, "a", "Travel", 1);
    status(&play, "b", "Observed", 0);
    assert_eq!(translation(&play, "a"), [11.0, 1.0, 0.0]);
    advance_replay_tick(&mut play, 2)?;
    status(&play, "a", "Ready", 0);
    advance_replay_tick(&mut play, 3)?;
    status(&play, "a", "Ready", 1);
    assert_eq!(translation(&play, "a"), [11.0, 1.0, 0.0]);
    Ok(())
}

#[test]
fn behavior_integer_comparison_handles_below_equal_and_overshoot_in_play() -> Result<()> {
    for (score, expected) in [
        (1, [true, true, false, false, false]),
        (2, [false, true, true, false, true]),
        (3, [false, false, true, true, false]),
    ] {
        let comparisons = ["less_than", "at_most", "at_least", "greater_than", "equals"];
        let entities: Vec<_> = comparisons
            .into_iter()
            .map(|comparison| {
                let condition = if comparison == "equals" {
                    json!({"type":"equals","variable":"score","value":2})
                } else {
                    json!({"type":"compare_integer","comparison":comparison,"variable":"score","value":2})
                };
                json!({"id":comparison,"name":comparison,"components":[component(json!({
                    "initial":"Waiting","states":[{"name":"Waiting"},{"name":"Reached"}],
                    "transitions":[{"from":"Waiting","to":"Reached","when":condition}]
                }))]})
            })
            .collect();
        let source = manifest(json!({
            "type":"entities","gameplay_values":{"score":score},"entities":entities
        }));
        let project = load(&source)?;
        let mut play = SceneRenderer::new(&project, 0)?;
        advance_replay_tick(&mut play, 0)?;
        for (comparison, passed) in comparisons.into_iter().zip(expected) {
            if passed {
                status(&play, comparison, "Reached", 0);
            } else {
                status(&play, comparison, "Waiting", 1);
            }
        }
    }
    Ok(())
}

#[test]
fn behavior_integer_comparison_rejects_non_integer_scene_variables() {
    let behavior = component(json!({
        "initial":"Waiting","states":[{"name":"Waiting"},{"name":"Reached"}],
        "transitions":[{"from":"Waiting","to":"Reached",
            "when":{"type":"compare_integer","comparison":"at_least","variable":"score","value":2}}]
    }));
    let mut source = manifest(json!({
        "type":"entities","entities":[{"id":"actor","name":"Actor","components":[behavior]}]
    }));
    for (value, label) in [(json!(2.0), "Number"), (json!(true), "Toggle")] {
        source["scenes"][0]["geometry"]["gameplay_values"] = json!({"score":value});
        let error = format!("{:#}", load(&source).unwrap_err());
        assert!(
            error.contains(&format!("operand for \"score\" must be {label}")),
            "{error}"
        );
    }
}

#[test]
fn behavior_state_output_reaches_animation_in_the_same_tick() -> Result<()> {
    let behavior = component(json!({
        "initial":"Ready","state_variable":"phase",
        "states":[{"name":"Ready"},{"name":"Broadcasting"}],
        "transitions":[{"from":"Ready","to":"Broadcasting","when":{"type":"after_ticks","ticks":1}}]
    }));
    let animation = json!({
        "type":"zeph/animation-state-machine","version":1,"fields":{
            "initial":"Standby",
            "states":[
                {"name":"Standby","clip":"Wide Sweep","looping":true},
                {"name":"Transmit","clip":"Counter Signal","looping":false}
            ],
            "transitions":[{"from":"Standby","to":"Transmit",
                "when":{"type":"equals","variable":"phase","value":"Broadcasting"}}]
        }
    });
    let source = manifest(json!({
        "type":"entities","gameplay_values":{"phase":"Default"},
        "entities":[{"id":"signal","name":"Signal","visual":{"type":"skinned","asset":"anim/gltf-signal-arm"},
            "components":[behavior,animation]}]
    }));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::read_with_assets(&root, serde_json::to_vec(&source)?.as_slice())?;
    let mut play = SceneRenderer::new(&project, 0)?;
    assert_eq!(
        play.animation_machine_state("signal"),
        Some(("Standby".into(), 0.0))
    );
    advance_replay_tick(&mut play, 0)?;
    status(&play, "signal", "Broadcasting", 0);
    assert_eq!(
        play.animation_machine_state("signal"),
        Some(("Transmit".into(), 0.0))
    );
    Ok(())
}

#[test]
fn behavior_consumes_3d_and_2d_sensor_events_on_their_fixed_tick() -> Result<()> {
    let machine = component(json!({
        "initial":"Waiting","state_variable":"phase",
        "states":[{"name":"Waiting"},{"name":"Alert"},{"name":"Duplicate"}],
        "transitions":[
            {"from":"Waiting","to":"Alert","when":{"type":"trigger","entity":"pad","phase":"entered"},
             "also":[{"type":"equals","variable":"detected","value":true}]},
            {"from":"Alert","to":"Duplicate","when":{"type":"trigger","entity":"pad","phase":"entered"}}
        ]
    }));
    let wire =
        json!({"event":"entered","variable":"detected","action":{"type":"set","value":true}});
    let declarations = json!({"phase":"","detected":false});
    let spatial = manifest(json!({
        "type":"entities","gameplay_values":declarations,
        "entities":[
            {"id":"actor","name":"Actor","transform":{"translation":[0,0.02,0]},"components":[machine]},
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.25,0],"scale":[6,0.25,2]}},
            {"id":"pad","name":"Pad","transform":{"translation":[0,0.8,0],"scale":[1,0.8,1]}}
        ],
        "character":{"actor":"actor","colliders":[
            {"entity":"floor"},{"entity":"pad","trigger":true,"connections":[wire]}
        ]}
    }));
    let mut planar = manifest(json!({
        "type":"entities","gameplay_values":declarations,"sensor_connections":{"pad":[wire]},
        "entities":[
            {"id":"actor","name":"Actor","components":[
                {"type":"zeph/character-body-2d","version":1},
                {"type":"zeph/circle-collider-2d","version":1},
                {"type":"zeph/top-down-movement","version":1},machine
            ]},
            {"id":"pad","name":"Pad","components":[
                {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":1,"sensor":true}}
            ]}
        ]
    }));
    planar["scenes"][0]["projection"] = json!("orthographic");
    for source in [spatial, planar] {
        let project = load(&source)?;
        let mut play = SceneRenderer::new(&project, 0)?;
        let mut router = Router::new(project.input_map())?;
        router.keyboard_button(Key::D, true, Default::default())?;
        play.apply_action_input(&router.next_tick())?;
        let moved = translation(&play, "actor");
        assert!(moved[0] > 0.0);
        status(&play, "actor", "Waiting", 0);
        assert_eq!(
            play.gameplay_values().unwrap()["detected"],
            GameplayValue::Toggle(true)
        );
        advance_replay_tick(&mut play, 0)?;
        status(&play, "actor", "Alert", 0);
        assert_eq!(
            play.gameplay_values().unwrap()["phase"],
            GameplayValue::Text("Alert".into())
        );
        assert_eq!(translation(&play, "actor"), moved);
        advance_replay_tick(&mut play, 1)?;
        status(&play, "actor", "Alert", 1);
    }
    Ok(())
}

#[test]
fn player_state_2d_passes_held_input_back_to_its_own_body() -> Result<()> {
    let behavior = component(json!({
        "initial":"Free move",
        "states":[{"name":"Free move","motion":{"type":"player_input"}},{"name":"Locked"}],
        "transitions":[
            {"from":"Free move","to":"Locked","when":{"type":"pressed","action":"interact"}},
            {"from":"Locked","to":"Free move","when":{"type":"after_ticks","ticks":8}}
        ]
    }));
    let body = [
        json!({"type":"zeph/character-body-2d","version":1}),
        json!({"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.2}}),
        json!({"type":"zeph/top-down-movement","version":1,"fields":{"speed":3}}),
    ];
    let mut source = manifest(json!({"type":"entities","entities":[
        {"id":"player","name":"Player","components":[body[0],body[1],body[2],behavior]},
        {"id":"other","name":"Other body","transform":{"translation":[0,-2,0]},
         "components":[body[0],body[1],body[2],component(json!({"initial":"Listening","states":[{"name":"Listening"}]}))]},
        {"id":"wall","name":"Wall","transform":{"translation":[0.9,0,0]},"components":[
            {"type":"zeph/box-collider-2d","version":1,"fields":{"width":0.2,"height":1}}
        ]}
    ]}));
    source["scenes"][0]["projection"] = json!("orthographic");
    let project = load(&source)?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    let x_position = |play: &SceneRenderer, name: &str| {
        play.physics_2d_snapshot()
            .unwrap()
            .bodies
            .into_iter()
            .find(|body| body.entity == name)
            .unwrap()
            .position[0]
    };
    router.keyboard_button(Key::D, true, Default::default())?;
    let mut locked = 0.0;
    for tick in 0..50 {
        if tick == 4 {
            router.keyboard_button(Key::E, true, Default::default())?;
        }
        play.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut play, tick)?;
        if tick == 4 {
            locked = x_position(&play, "player");
            assert!(locked > 0.2);
            status(&play, "player", "Locked", 0);
        } else if (5..=12).contains(&tick) {
            assert_eq!(x_position(&play, "player"), locked);
        } else if tick == 13 {
            assert!(x_position(&play, "player") > locked + 0.04);
            assert!(x_position(&play, "other") > locked + 0.35);
        }
    }
    assert!((0.58..0.61).contains(&x_position(&play, "player")));
    assert!(x_position(&play, "other") > 2.4);
    let restart = SceneRenderer::new(&project, 0)?;
    status(&restart, "player", "Free move", 0);
    assert_eq!(x_position(&restart, "player"), 0.0);
    Ok(())
}

#[test]
fn behavior_2d_motors_keep_prefab_sensors_and_resolved_animation_independent() -> Result<()> {
    let behavior = component(json!({
        "initial":"Patrol",
        "states":[{"name":"Patrol","motion":{"type":"motor2d","direction":[1,0]}},{"name":"Hold"}],
        "transitions":[{"from":"Patrol","to":"Hold","when":{"type":"trigger","entity":"pad","phase":"entered"}}]
    }));
    let body = json!([
        {"type":"zeph/character-body-2d","version":1},
        {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.2}},
        {"type":"zeph/top-down-movement","version":1,"fields":{"speed":3.0}}
    ]);
    let mut motor = body.as_array().unwrap().clone();
    motor.push(behavior);
    let mut source = manifest(json!({
        "type":"entities",
        "entities":[
            {"id":"west","name":"West","transform":{"translation":[-2,1,0]}},
            {"id":"east","name":"East","transform":{"translation":[-2,-1,0]}},
            {"id":"player","name":"Player","transform":{"translation":[-2,-3,0]},"components":body},
            {"id":"wall","name":"Wall","transform":{"translation":[-1,1,0]},"components":[
                {"type":"zeph/box-collider-2d","version":1,"fields":{"width":0.2,"height":1}}
            ]}
        ],
        "prefab_instances":[{"anchor":"west","prefab":"guard"},{"anchor":"east","prefab":"guard"}]
    }));
    source["scenes"][0]["projection"] = json!("orthographic");
    source["prefabs"] = json!({"guard":{"version":1,"entities":[
        {"id":"motor","name":"Guard","components":motor},
        {"id":"pad","name":"Stop pad","transform":{"translation":[2,0,0]},"components":[
            {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.22,"sensor":true}}
        ]},
        {"id":"art","name":"Sprite","parent":"motor",
         "visual":{"type":"sprite","texture":"texture/checker","size":[0.5,0.5]},
         "components":[
            {"type":"zeph/sprite-animation","version":1,"fields":{"initial":"Rest","clips":[
                {"name":"Rest","fps":8,"frames":[[0,0,16,16]]},
                {"name":"Walk","fps":8,"frames":[[16,0,16,16],[32,0,16,16]]}
            ]}},
            {"type":"zeph/animation-state-machine","version":1,"fields":{"initial":"Rest","states":[
                {"name":"Rest","clip":"Rest","looping":true},{"name":"Stride","clip":"Walk","looping":true}
            ],"transitions":[
                {"from":"Rest","to":"Stride","when":{"type":"controller_speed","speed":"horizontal","comparison":"above","meters_per_second":0.2}},
                {"from":"Stride","to":"Rest","when":{"type":"controller_speed","speed":"horizontal","comparison":"at_or_below","meters_per_second":0.2}}
            ]}}
        ]}
    ]}});
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::read_with_assets(&root, serde_json::to_vec(&source)?.as_slice())?;
    let scene = project.scenes[0].entities().unwrap();
    let member = |anchor: &str, name: &str| {
        scene
            .entities
            .iter()
            .find(|entity| {
                scene
                    .prefab_member(&entity.id)
                    .is_some_and(|member| member.anchor == anchor && member.source == name)
            })
            .unwrap()
            .id
            .as_str()
    };
    let (west, east) = (member("west", "motor"), member("east", "motor"));
    let (west_art, east_art) = (member("west", "art"), member("east", "art"));
    let position = |play: &SceneRenderer, name: &str| {
        play.physics_2d_snapshot()
            .unwrap()
            .bodies
            .into_iter()
            .find(|body| body.entity == name)
            .unwrap()
            .position
    };
    let animation =
        |play: &SceneRenderer, name: &str| play.animation_machine_state(name).unwrap().0;
    let mut play = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    let mut held = None;
    for tick in 0..46 {
        if tick == 16 {
            router.keyboard_button(Key::D, true, Default::default())?;
        }
        play.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut play, tick)?;
        assert_eq!(play.behavior_machine_status(west).unwrap().0, "Patrol");
        let east_now = position(&play, east);
        if let Some(previous) = held {
            assert_eq!(east_now, previous);
            assert_eq!(animation(&play, east_art), "Rest");
        } else if play.behavior_machine_status(east).unwrap().0 == "Hold" {
            assert_eq!(animation(&play, east_art), "Stride");
            held = Some(east_now);
        }
        if tick == 22 {
            assert!((-1.31..-1.30).contains(&position(&play, west)[0]));
            assert_eq!(animation(&play, west_art), "Rest");
            assert_eq!(animation(&play, east_art), "Stride");
        }
    }
    assert!(held.is_some());
    assert!(position(&play, "player")[0] > -1.0);
    let restarted = SceneRenderer::new(&project, 0)?;
    status(&restarted, west, "Patrol", 0);
    status(&restarted, east, "Patrol", 0);
    assert_eq!(position(&restarted, east), [-2.0, -1.0]);
    Ok(())
}

#[test]
fn behavior_ping_pong_reflects_through_multiple_endpoints_and_indexed_children_follow() -> Result<()>
{
    let mut entities = vec![
        json!({"id":"mover","name":"Mover","transform":{"translation":[3,0,0]},"components":[component(json!({
            "initial":"Patrol","states":[{"name":"Patrol",
                "motion":{"type":"ping_pong","offset":[0.25,0,0],"speed":48}}]
        }))]}),
        json!({"id":"child","name":"Child","parent":"mover","visual":{"type":"cube"},
            "transform":{"translation":[1,0,0]}}),
    ];
    entities.extend(
        (0..zeph_rhi::MAX_VERTICES / crate::geometry::CUBE_VERTICES).map(|index| {
            json!({"id":format!("cube-{index}"),"name":"Cube","visual":{"type":"cube"},
            "transform":{"translation":[20.0+index as f32,0,0]}})
        }),
    );
    let project = load(&manifest(json!({"type":"entities","entities":entities})))?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let sample = |play: &mut SceneRenderer, time| -> Result<f32> {
        let frame = play.frame_at_current_pose(
            &project,
            zeph_rhi::Extent {
                width: 640,
                height: 480,
            },
            time,
        )?;
        Ok(frame
            .visibility_instances()
            .expect("indexed frame")
            .iter()
            .map(|instance| instance.center_half_size[0])
            .min_by(f32::total_cmp)
            .unwrap())
    };
    let initial = sample(&mut play, Duration::ZERO)?;
    advance_replay_tick(&mut play, 0)?;
    assert!((translation(&play, "mover")[0] - 3.2).abs() < 1e-5);
    let elapsed = play.simulation_elapsed();
    assert!((sample(&mut play, elapsed)? - initial - 0.2).abs() < 1e-5);
    advance_replay_tick(&mut play, 1)?;
    assert!((translation(&play, "mover")[0] - 3.1).abs() < 1e-5);
    Ok(())
}
