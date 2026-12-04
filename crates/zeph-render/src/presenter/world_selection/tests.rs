use anyhow::Result;
use serde_json::json;
use zeph_input::{Context, Control, Device, DeviceKind, Event, GamepadControl, Key, Router};

use super::*;
use crate::{
    Project,
    action_replay::{Recorder, Recording, advance_replay_tick},
};

#[test]
fn world_selection_replays_keyboard_and_gamepad_edges_and_yields_to_menu() -> Result<()> {
    let behavior = json!({
        "type":"zeph/behavior-state-machine","version":1,"fields":{
            "initial":"Idle","states":[{"name":"Idle"},{"name":"Focus"},{"name":"Active"}],
            "transitions":[
                {"from":"Idle","to":"Focus","when":{"type":"world_focused"}},
                {"from":"Focus","to":"Active","when":{"type":"world_activated"}},
                {"from":"Focus","to":"Idle","when":{"type":"world_unfocused"}},
                {"from":"Active","to":"Focus","when":{"type":"world_focused"}},
                {"from":"Active","to":"Idle","when":{"type":"world_unfocused"}}
            ]
        }
    });
    let selectable =
        |order| json!({"type":"zeph/world-selectable","version":1,"fields":{"order":order}});
    let names = ["world_next", "world_previous", "world_activate"];
    let controls = [
        json!({"keyboard":"page_down"}),
        json!({"gamepad":"dpad_left"}),
        json!({"gamepad":"button_x"}),
    ];
    let bindings: Vec<_> = names
        .into_iter()
        .zip(controls)
        .map(|(action, control)| {
            json!({
                "context":"gameplay","action":{"named":action},"control":control
            })
        })
        .collect();
    let source = json!({
        "version":1,"title":"Focus","default_scene":"main",
        "input_bindings":{"named_actions":names,"bindings":bindings},
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],"geometry":{
            "type":"entities",
            "world_selection":{"next":names[0],"previous":names[1],"activate":names[2]},
            "entities":[
                {"id":"second","name":"Second","components":[selectable(30),behavior.clone()]},
                {"id":"first","name":"First","components":[selectable(-5),behavior]},
                {"id":"other","name":"Non-selectable"}
            ]
        }}]
    });
    let load = |manifest: &serde_json::Value| {
        Project::read_manifest(serde_json::to_vec(manifest)?.as_slice())
    };
    let project = load(&source)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    assert!(scene.uses_action_input(&project));
    assert!(scene.supports_action_replay(&project));
    assert!(scene.requires_input_tick_simulation());
    assert!(scene.requires_synchronized_actor_ticks());
    let mut recorder = Recorder::live(&project, &scene, 0)?;
    let mut router = Router::new(project.input_map())?;
    let gamepad = Device {
        kind: DeviceKind::Gamepad,
        id: 0,
    };

    let mut tick = 0;
    let mut run = |router: &mut Router, first, second| -> Result<()> {
        let frame = router.next_tick();
        scene.apply_action_input(&frame)?;
        advance_replay_tick(&mut scene, tick)?;
        recorder.live_scene_step(frame, &scene)?;
        tick += 1;
        assert_eq!(scene.behavior_machine_status("first").unwrap().0, first);
        assert_eq!(scene.behavior_machine_status("second").unwrap().0, second);
        Ok(())
    };
    let press = |router: &mut Router, button, pressed| {
        router.event(Event::Button {
            device: gamepad,
            control: Control::Gamepad(button),
            pressed,
            modifiers: Default::default(),
        })
    };

    press(&mut router, GamepadControl::ButtonX, true)?;
    run(&mut router, "Idle", "Idle")?;
    press(&mut router, GamepadControl::ButtonX, false)?;
    router.keyboard_button(Key::PageDown, true, Default::default())?;
    run(&mut router, "Focus", "Idle")?;
    run(&mut router, "Focus", "Idle")?;
    router.keyboard_button(Key::PageDown, false, Default::default())?;
    press(&mut router, GamepadControl::DpadLeft, true)?;
    run(&mut router, "Idle", "Focus")?;
    press(&mut router, GamepadControl::DpadLeft, false)?;
    router.event(Event::SetContext {
        context: Context::Menu,
    })?;
    press(&mut router, GamepadControl::ButtonX, true)?;
    run(&mut router, "Idle", "Idle")?;
    router.event(Event::SetContext {
        context: Context::Gameplay,
    })?;
    run(&mut router, "Idle", "Focus")?;
    press(&mut router, GamepadControl::ButtonX, false)?;
    press(&mut router, GamepadControl::ButtonX, true)?;
    run(&mut router, "Idle", "Active")?;
    run(&mut router, "Idle", "Focus")?;
    run(&mut router, "Idle", "Focus")?;
    press(&mut router, GamepadControl::ButtonX, false)?;
    router.keyboard_button(Key::PageDown, true, Default::default())?;
    run(&mut router, "Focus", "Idle")?;
    let tape = recorder.finish().encode()?;

    let mut rebound = source;
    rebound["input_bindings"]["bindings"][0]["control"]["keyboard"] = json!("tab");
    let rebound = load(&rebound)?;
    let mut replay = SceneRenderer::new(&rebound, 0)?;
    Recording::parse(&tape)?.run(&rebound, 0, &mut replay, [960.0, 600.0])?;
    for id in ["first", "second"] {
        assert_eq!(
            scene.behavior_machine_status(id),
            replay.behavior_machine_status(id)
        );
    }
    Ok(())
}

#[test]
fn world_selection_skips_hidden_ancestors_and_continues_after_a_target_is_hidden() -> Result<()> {
    let mut runtime = Runtime::default();
    let parent = runtime.spawn(None, Default::default(), None, None)?;
    let hidden = runtime.spawn(Some(parent), Default::default(), None, None)?;
    let first = runtime.spawn(None, Default::default(), None, None)?;
    let last = runtime.spawn(None, Default::default(), None, None)?;
    for (id, order) in [(hidden, -1), (first, 1), (last, 2)] {
        runtime.insert_component(id, zeph_scene::WorldSelectable(order))?;
    }
    runtime.set_subtree_visible(parent, false)?;
    let step = |runtime: &Runtime, cursor, forward| {
        runtime.with_visible_world_selectables(|targets| navigate(targets, cursor, forward))
    };
    assert_eq!(step(&runtime, None, true), Some((1, first)));
    assert_eq!(step(&runtime, None, false), Some((2, last)));
    runtime.set_subtree_visible(first, false)?;
    assert!(!runtime.is_world_selectable_visible(first));
    assert_eq!(step(&runtime, Some((1, first)), true), Some((2, last)));
    runtime.set_subtree_visible(parent, true)?;
    assert_eq!(step(&runtime, Some((2, last)), true), Some((-1, hidden)));
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn world_selection_enrolls_and_retires_spawned_prefab_members() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let script = temp.path().join("assets/script/spawn-station.luau");
    std::fs::create_dir_all(script.parent().unwrap())?;
    std::fs::write(
        script,
        r#"--@property {"name":"station","type":"prefab","default":null}
local branch
return function(tick, _, _, _, gameplay)
    if tick == 1 then
        branch = assert(world.spawn(script.station, {x=0,y=0,z=0}))
    end
    local selection = gameplay.world_selection
    local point = selection.focused and selection.focused:translation()
    local name = if point then (if point.x > 1 then "Prefab station" else "Fixed station") else "No focus"
    if selection.activated then
        assert(name == "Prefab station" and world.despawn(branch))
    end
    return {}, {values={observed=name}}
end
"#,
    )?;
    let manifest = json!({
        "version":1,"title":"Focus","default_scene":"main",
        "input_bindings":{"named_actions":["world_next","world_previous","world_activate"],"bindings":[
            {"context":"gameplay","action":{"named":"world_next"},"control":{"keyboard":"page_down"}},
            {"context":"gameplay","action":{"named":"world_previous"},"control":{"keyboard":"page_up"}},
            {"context":"gameplay","action":{"named":"world_activate"},"control":{"keyboard":"enter"}}
        ]},
        "prefabs":{"station":{"version":1,"entities":[{"id":"sign","name":"Sign",
            "transform":{"translation":[3,0,0]},
            "components":[{"type":"zeph/world-selectable","version":1,"fields":{"order":10}}]
        }]}},
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],"geometry":{
            "type":"entities","gameplay_values":{"observed":"No focus"},
            "world_selection":{"next":"world_next","previous":"world_previous","activate":"world_activate"},
            "entities":[{"id":"fixed","name":"Fixed station",
                "components":[{"type":"zeph/world-selectable","version":1,"fields":{}}]},
                {"id":"listener","name":"Listener","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{"source":"script/spawn-station",
                        "script_property/script/spawn-station/station":{"type":"prefab","value":"station"}}}
                ]}
            ]
        }}]
    });
    std::fs::write(
        temp.path().join("project.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    let project = Project::load(temp.path())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut recorder = Recorder::live(&project, &scene, 0)?;
    let mut router = Router::new(project.input_map())?;
    for (tick, (control, expected)) in [
        (None, "No focus"),
        (Some((Key::PageUp, true)), "Prefab station"),
        (Some((Key::Enter, true)), "Prefab station"),
        (Some((Key::Enter, false)), "No focus"),
        (Some((Key::PageDown, true)), "Fixed station"),
    ]
    .into_iter()
    .enumerate()
    {
        if let Some((key, pressed)) = control {
            router.keyboard_button(key, pressed, Default::default())?;
        }
        let frame = router.next_tick();
        scene.apply_action_input(&frame)?;
        advance_replay_tick(&mut scene, tick as u32)?;
        recorder.live_scene_step(frame, &scene)?;
        assert_eq!(scene.entity_script_fault("listener"), None);
        assert_eq!(
            scene.gameplay_values().unwrap()["observed"],
            crate::GameplayValue::Text(expected.into())
        );
    }
    let mut replay = SceneRenderer::new(&project, 0)?;
    recorder
        .finish()
        .run(&project, 0, &mut replay, [960.0, 600.0])?;
    assert_eq!(
        scene.gameplay_values().as_deref(),
        replay.gameplay_values().as_deref()
    );
    Ok(())
}
