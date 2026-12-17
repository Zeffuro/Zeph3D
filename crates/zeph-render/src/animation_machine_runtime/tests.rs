use std::{path::Path, time::Duration};

use anyhow::Result;
use serde_json::{Value, json};
use zeph_input::{Action, ActionMap, ActionName, PlayerActions};

use crate::{
    AnimationControllerSample, Project, SceneRenderer,
    editing::{EditCommand, EditSession, EntityPropertyEdit},
};

fn source() -> Result<Vec<u8>> {
    let machine = |action| {
        json!({
            "type": "zeph/animation-state-machine", "version": 1, "fields": {
                "initial": "Standby", "states": [
                    {"name": "Standby", "clip": "Wide Sweep", "looping": true},
                    {"name": "Transmit", "clip": "Counter Signal", "looping": false},
                ], "transitions": [
                    {"from": "Standby", "to": "Transmit", "when": {"type": "pressed", "action": {"named": action}}, "blend_seconds": 0.05},
                    {"from": "Transmit", "to": "Standby", "when": {"type": "finished"}}
                ]
            }
        })
    };
    let manifest = json!({
        "version": 1, "title": "Animation machines", "default_scene": "props",
        "input_bindings": {"bindings": [], "named_actions": ["transmit-a", "transmit-b"]},
        "scenes": [{"id":"props", "title":"Props", "background":[0,0,0], "geometry":{
            "type":"entities", "entities": [
                {"id":"arm-a", "name":"Arm A", "visual":{"type":"skinned", "asset":"anim/gltf-signal-arm"}, "components":[machine("transmit-a")]},
                {"id":"arm-b", "name":"Arm B", "visual":{"type":"skinned", "asset":"anim/gltf-signal-arm"}, "components":[machine("transmit-b")]},
            ]
        }}]
    });
    Ok(serde_json::to_vec(&manifest)?)
}

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase")
}

fn press(name: &str) -> Result<PlayerActions> {
    let action = Action::Named(ActionName::new(name)?);
    Ok(serde_json::from_value(
        json!({"held":[], "pressed":[action], "released":[]}),
    )?)
}

fn time(tick: u64) -> Duration {
    Duration::from_nanos((tick * 1_000_000_000).div_ceil(60))
}

#[cfg(feature = "luau")]
#[test]
fn spawned_animators_sample_every_committed_tick_and_retire() -> Result<()> {
    use std::collections::BTreeMap;

    use super::{AnimationMachines, PrefabAnimator, resolve};
    use zeph_scene::{
        LocalTransform, Runtime,
        prefab_spawn::{PrefabSpawnEvent, PrefabSpawnNode},
    };

    let project = Project::read_with_assets(&root(), source()?.as_slice())?;
    let scene = project.scenes[0].entities().unwrap();
    let machine = project.animation_machine(&scene.entities[0])?.unwrap();
    let asset = zeph_asset::AssetId::parse("anim/gltf-signal-arm")?;
    let animator = resolve(project.animation_asset(&asset).unwrap(), &machine)?;
    let mut runtime = Runtime::default();
    let spawner = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.set_prefab_spawn_capacity(2, 0);
    runtime.register_observed_spawn_prefab(
        "pickup",
        vec![PrefabSpawnNode {
            parent: None,
            local: LocalTransform::default(),
            visual: None,
            visual_transform: Default::default(),
            visible: true,
        }],
        0,
        0,
    )?;
    runtime.enable_prefab_spawn_for(spawner, ["pickup"])?;
    runtime.attach_luau(
        spawner,
        "spawn",
        r#"
        local early
        return function(tick)
            if tick == 1 then early = assert(world.spawn("pickup", {x=0,y=0,z=0}))
            elseif tick == 3 then assert(world.spawn("pickup", {x=1,y=0,z=0}))
            elseif tick == 6 then assert(world.despawn(early)) end
            return {}
        end
    "#,
        0.,
    )?;

    let mut machines = AnimationMachines::default();
    machines.set_spawn_recipes(BTreeMap::from([(
        0,
        vec![PrefabAnimator {
            member: 0,
            sprite: false,
            property_target: false,
            animator,
        }],
    )]));
    assert!(machines.install(
        &mut runtime,
        scene,
        &std::collections::HashMap::new(),
        false
    ));
    assert_eq!(runtime.advance_current_pose(time(5))?.time.tick, 5);
    let phases = |runtime: &Runtime| {
        runtime
            .read_fixed_gameplay::<AnimationMachines, _>(|machines| {
                machines
                    .poses()
                    .map(|(_, pose)| pose.current.seconds)
                    .collect::<Vec<_>>()
            })
            .unwrap()
    };
    let active = phases(&runtime);
    assert_eq!(active.len(), 2);
    assert!(
        (active[0] - 4. / 60.).abs() < 1e-6 && (active[1] - 2. / 60.).abs() < 1e-6,
        "{active:?}"
    );
    let entities: Vec<_> = runtime
        .take_prefab_spawn_events()
        .into_iter()
        .map(|event| match event {
            PrefabSpawnEvent::Spawned { entities, .. } => entities[0],
            PrefabSpawnEvent::Retired { .. } => unreachable!(),
        })
        .collect();
    let phase = |runtime: &Runtime, entity| {
        runtime
            .read_fixed_animation::<AnimationMachines, _>(|machines, properties| {
                machines.inspect_spawned_with_inputs(entity, properties, |state, _| state.seconds)
            })
            .flatten()
    };
    assert_eq!(phase(&runtime, entities[0]), Some(active[0]));
    assert_eq!(phase(&runtime, entities[1]), Some(active[1]));
    assert_eq!(runtime.advance_current_pose(time(2))?.time.tick, 7);
    let remaining = phases(&runtime);
    assert_eq!(remaining.len(), 1);
    assert!((remaining[0] - 4. / 60.).abs() < 1e-6, "{remaining:?}");
    assert_eq!(phase(&runtime, entities[0]), None);
    assert_eq!(phase(&runtime, entities[1]), Some(remaining[0]));
    assert_eq!(runtime.luau_fault(spawner), None);
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn spawned_animation_inputs_commit_before_evaluation_and_survive_only_on_their_own_copy()
-> Result<()> {
    use std::collections::{BTreeMap, HashMap};

    use super::{AnimationMachines, PrefabAnimator, resolve};
    use crate::{AnimationCondition, AnimationInputValue};
    use zeph_gameplay::script_properties::{Field, Instance, Rule, Value};
    use zeph_scene::{
        LocalTransform, Runtime, SpawnedLuauRecipe,
        prefab_spawn::{
            PrefabSpawnEvent, PrefabSpawnNode, ScriptMember, ScriptRecipe, ScriptRecipes,
        },
    };

    let project = Project::read_with_assets(&root(), source()?.as_slice())?;
    let scene = project.scenes[0].entities().unwrap();
    let mut machine = project
        .animation_machine(&scene.entities[0])?
        .unwrap()
        .into_owned();
    let toggle = |value| AnimationCondition::InputEquals {
        input: "armed".into(),
        value: AnimationInputValue::Toggle(value),
    };
    machine.inputs.extend([
        ("armed".into(), AnimationInputValue::Toggle(false)),
        ("power".into(), AnimationInputValue::Number(0.0)),
    ]);
    machine.transitions[0].when = toggle(true);
    machine.transitions[0]
        .also
        .push(AnimationCondition::InputEquals {
            input: "power".into(),
            value: AnimationInputValue::Number(0.5),
        });
    machine.transitions[0].blend_seconds = 0.0;
    machine.transitions[1].when = toggle(false);
    let skin = project
        .animation_asset(&zeph_asset::AssetId::parse("anim/gltf-signal-arm")?)
        .unwrap();
    let animator = resolve(skin, &machine)?;
    let mut runtime = Runtime::default();
    let spawner = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.attach_luau(
        spawner,
        "spawner",
        r#"
        local first
        return function(tick)
            if tick == 1 then first = assert(world.spawn("pickup", {x=0,y=0,z=0}))
            elseif tick == 3 or tick == 7 then assert(world.spawn("pickup", {x=1,y=0,z=0}))
            elseif tick == 6 then assert(world.despawn(first)) end
            return {}
        end
    "#,
        0.,
    )?;
    let declared = Instance::new(
        [Field {
            name: "target".into(),
            rule: Rule::Entity,
        }]
        .into(),
        vec![Value::Entity(Some("target".into()))],
    )
    .map_err(anyhow::Error::msg)?;
    let recipe = SpawnedLuauRecipe::new(
        "reader",
        r#"
        local age = 0
        local target = entities.target
        return function(tick)
            age += 1
            local animator = assert(target:component("zeph/animation-state-machine"))
            if age == 1 then
                assert(animator.state == "Standby" and not animator.armed and animator.power == 0)
                animator.armed = true
                animator.power = 0.5
                assert(animator.state == "Standby" and animator.armed and animator.power == 0.5)
            elseif age == 2 then
                assert(animator.state == "Transmit" and animator.armed and animator.power == 0.5)
                animator.armed = false
                if tick == 3 then error("discard staged animation write") end
            else
                assert(animator.state == "Standby" and not animator.armed)
            end
            return {}
        end
    "#
        .into(),
        0.,
        Some(declared),
    )?;
    let node = |parent| PrefabSpawnNode {
        parent,
        local: LocalTransform::default(),
        visual: None,
        visual_transform: Default::default(),
        visible: true,
    };
    runtime.set_prefab_spawn_capacity(4, 0);
    runtime.register_scripted_spawn_prefab(
        "pickup",
        vec![node(None), node(Some(0))],
        0,
        Some(0),
        ScriptRecipes {
            members: vec![ScriptMember {
                node: 0,
                name: "reader".into(),
                recipe: ScriptRecipe::Luau(recipe),
                prefabs: Vec::new(),
            }],
            references: HashMap::from([("target".into(), (1, true))]),
            ..ScriptRecipes::default()
        },
    )?;
    runtime.enable_prefab_spawn_for(spawner, ["pickup"])?;
    let mut machines = AnimationMachines::default();
    machines.set_spawn_recipes(BTreeMap::from([(
        0,
        vec![PrefabAnimator {
            member: 1,
            sprite: false,
            property_target: true,
            animator,
        }],
    )]));
    assert!(machines.install(&mut runtime, scene, &HashMap::new(), false));

    let states = |runtime: &Runtime| {
        runtime
            .read_fixed_gameplay::<AnimationMachines, _>(|machines| {
                machines
                    .spawned
                    .iter()
                    .map(|entry| entry.animator.snapshot().state.to_owned())
                    .collect::<Vec<_>>()
            })
            .unwrap()
    };
    let read_inputs = |runtime: &Runtime| {
        runtime
            .read_fixed_animation::<AnimationMachines, _>(|machines, properties| {
                machines
                    .spawned
                    .iter()
                    .map(|entry| {
                        machines
                            .inspect_with_inputs(&entry.entity, properties, |_, inputs| {
                                inputs
                                    .unwrap()
                                    .inputs()
                                    .map(|(_, value)| value)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap()
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap()
    };
    let defaults = [
        AnimationInputValue::Toggle(false),
        AnimationInputValue::Number(0.0),
    ];
    let armed = [
        AnimationInputValue::Toggle(true),
        AnimationInputValue::Number(0.5),
    ];
    let disarmed = [
        AnimationInputValue::Toggle(false),
        AnimationInputValue::Number(0.5),
    ];
    runtime.advance_current_pose(time(1))?;
    let events = runtime.take_prefab_spawn_events();
    let [PrefabSpawnEvent::Spawned { entities, .. }] = events.as_slice() else {
        panic!("initial script and animated target should both spawn");
    };
    assert_eq!(states(&runtime), ["Standby"]);
    assert_eq!(read_inputs(&runtime), [defaults]);
    runtime.advance_current_pose(time(1))?;
    assert_eq!(states(&runtime), ["Transmit"]);
    assert_eq!(read_inputs(&runtime), [armed]);
    runtime.advance_current_pose(time(1))?;
    assert_eq!(states(&runtime), ["Transmit", "Standby"]);
    assert_eq!(read_inputs(&runtime), [armed, defaults]);
    assert!(
        runtime
            .luau_fault(entities[0])
            .unwrap()
            .contains("discard staged animation write")
    );
    runtime.advance_current_pose(time(1))?;
    assert_eq!(states(&runtime), ["Transmit", "Transmit"]);
    runtime.advance_current_pose(time(1))?;
    assert_eq!(states(&runtime), ["Transmit", "Standby"]);
    assert_eq!(read_inputs(&runtime), [armed, disarmed]);
    runtime.advance_current_pose(time(1))?;
    assert_eq!(states(&runtime), ["Standby"]);
    assert_eq!(runtime.luau_fault(entities[0]), None);
    runtime.advance_current_pose(time(1))?;
    assert_eq!(states(&runtime), ["Standby", "Standby"]);
    assert_eq!(read_inputs(&runtime), [disarmed, defaults]);
    runtime.advance_current_pose(time(1))?;
    assert_eq!(states(&runtime), ["Standby", "Transmit"]);
    assert_eq!(runtime.luau_fault(spawner), None);
    Ok(())
}

#[test]
fn animator_only_scene_routes_actions_and_keeps_independent_fixed_clocks() -> Result<()> {
    let project = Project::read_with_assets(&root(), source()?.as_slice())?;
    let skin = project
        .animation_asset(&zeph_asset::AssetId::parse("anim/gltf-signal-arm")?)
        .unwrap();
    let finish = (skin.clips()[1].duration * 60.0).ceil() as u64 + 20;
    assert!(project.scene_supports_replay(0));
    let mut play = SceneRenderer::new(&project, 0)?;
    assert!(play.requires_input_tick_simulation());
    play.apply_input(&press("transmit-a")?)?;
    play.advance_simulation(time(1))?;
    let state = |play: &SceneRenderer, entity| play.animation_machine_state(entity).unwrap();
    assert_eq!(state(&play, "arm-a"), ("Transmit".into(), 0.0));
    assert_eq!(state(&play, "arm-b").0, "Standby");
    play.advance_simulation(time(4))?;
    let (phase, seconds) = state(&play, "arm-a");
    assert_eq!(phase, "Transmit");
    assert!(seconds > 0.04);
    play.apply_input(&press("transmit-b")?)?;
    play.advance_simulation(time(5))?;
    assert!(state(&play, "arm-a").1 > seconds);
    assert_eq!(state(&play, "arm-b"), ("Transmit".into(), 0.0));
    for tick in 6..=finish {
        play.advance_simulation(time(tick))?;
    }
    assert_eq!(state(&play, "arm-a").0, "Standby");
    assert_eq!(state(&play, "arm-b").0, "Standby");
    Ok(())
}

#[test]
fn unsubscribed_animation_inputs_still_evaluate_authored_defaults() -> Result<()> {
    use super::{AnimationMachines, AnimationTarget, resolve};
    use crate::{AnimationCondition, AnimationInputValue};
    use std::collections::HashMap;
    use zeph_scene::{LocalTransform, Runtime};

    let project = Project::read_with_assets(&root(), source()?.as_slice())?;
    let scene = project.scenes[0].entities().unwrap();
    let mut machine = project
        .animation_machine(&scene.entities[0])?
        .unwrap()
        .into_owned();
    machine
        .inputs
        .insert("armed".into(), AnimationInputValue::Toggle(true));
    machine.transitions[0].when = AnimationCondition::InputEquals {
        input: "armed".into(),
        value: AnimationInputValue::Toggle(true),
    };
    let skin = project
        .animation_asset(&zeph_asset::AssetId::parse("anim/gltf-signal-arm")?)
        .unwrap();
    let mut runtime = Runtime::default();
    let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let mut machines = AnimationMachines::default();
    machines.add(AnimationTarget::Skin(0), "arm-a", resolve(skin, &machine)?);
    assert!(machines.install(
        &mut runtime,
        scene,
        &HashMap::from([(entity, "arm-a".into())]),
        false
    ));
    runtime.advance_current_pose(time(1))?;
    assert_eq!(
        runtime.read_fixed_gameplay::<AnimationMachines, _>(|machines| {
            assert!(machines.entries[0].property_owner.is_none());
            machines.state("arm-a").unwrap()
        }),
        Some(("Transmit".into(), 0.0))
    );
    Ok(())
}

#[test]
fn animator_dependencies_reject_invalid_edits_without_changing_history() -> Result<()> {
    let mut session = EditSession::read_manifest(br#"{"version":1,"title":"Empty","default_scene":"main","scenes":[{"id":"main","title":"Main","background":[0,0,0],"geometry":{"type":"entities","entities":[]}}]}"#.as_slice())?;
    let mut manifest: Value = serde_json::from_slice(&source()?)?;
    let geometry = &mut manifest["scenes"][0]["geometry"];
    geometry["gameplay_values"] = json!({"armed": false});
    geometry["entities"][1]["components"][0]["fields"]["transitions"][0]["when"] =
        json!({"type": "equals", "variable": "armed", "value": true});
    session.restore_manifest(&root(), serde_json::to_vec(&manifest)?.as_slice())?;
    let original = session.inspect_scene("props")?;
    let original = serde_json::to_value(original)?;
    assert!(
        session
            .execute(EditCommand::SetInputMap {
                map: ActionMap::default()
            })
            .is_err()
    );
    assert!(
        session
            .execute(EditCommand::SetGameplayValue {
                scene: "props".into(),
                name: "armed".into(),
                value: None,
            })
            .unwrap_err()
            .to_string()
            .contains("animation state machine")
    );
    let mut fields = original["geometry"]["entities"][0]["components"][0]["fields"].clone();
    fields["states"][0]["clip"] = Value::String("Does not exist".into());
    let value = Some(Box::new(serde_json::from_value(fields)?));
    assert!(
        session
            .execute(EditCommand::SetEntityProperty {
                scene: "props".into(),
                entities: vec!["arm-a".into()],
                property: EntityPropertyEdit::AnimationStateMachine { value },
            })
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(session.inspect_scene("props")?)?,
        original
    );
    assert!(!session.can_undo());
    Ok(())
}

#[test]
fn animator_replay_rejects_a_changed_referenced_game_default() -> Result<()> {
    let mut manifest: Value = serde_json::from_slice(&source()?)?;
    manifest["game_variables"] = json!({"armed": false, "unrelated": false});
    manifest["scenes"][0]["geometry"]["entities"][0]["components"][0]["fields"]["transitions"][0]
        ["also"] = json!([{"type": "equals", "variable": "game/armed", "value": true}]);
    let load = |manifest: &Value| {
        Project::read_with_assets(&root(), serde_json::to_vec(manifest)?.as_slice())
    };
    let original = load(&manifest)?;
    let play = SceneRenderer::new(&original, 0)?;
    let recording = crate::action_replay::Recorder::new(&original, &play, 0, 1, None)?
        .finish()
        .encode()?;
    let check = |manifest: &Value| -> Result<()> {
        let project = load(manifest)?;
        let mut play = SceneRenderer::new(&project, 0)?;
        crate::action_replay::Recording::parse(&recording)?.run_elapsed(
            &project,
            0,
            &mut play,
            [960.0, 540.0],
        )?;
        Ok(())
    };
    manifest["game_variables"]["unrelated"] = json!(true);
    check(&manifest)?;
    manifest["game_variables"]["armed"] = json!(true);
    assert!(
        check(&manifest)
            .unwrap_err()
            .to_string()
            .contains("differs from the recording")
    );
    Ok(())
}

#[test]
fn animation_direction_uses_camera_facing_and_resolved_travel_at_a_wall() -> Result<()> {
    let mut manifest: Value = serde_json::from_slice(&source()?)?;
    let geometry = &mut manifest["scenes"][0]["geometry"];
    geometry["entities"][0]["parent"] = json!("actor");
    geometry["entities"][0]["components"][0]["fields"] = json!({
        "initial": "Idle", "states": [
            {"name": "Idle", "clip": "Wide Sweep", "looping": true},
            {"name": "Strafe", "clip": "Counter Signal", "looping": true}
        ], "transitions": [
            {"from": "Idle", "to": "Strafe", "when": {"type": "controller_direction", "direction":"right"},
             "also":[{"type":"controller_speed","speed":"horizontal","comparison":"above","meters_per_second":0.1}]},
            {"from": "Strafe", "to": "Idle", "when": {
                "type":"controller_speed","speed":"horizontal","comparison":"at_or_below","meters_per_second":0.1}}
        ]
    });
    geometry["entities"].as_array_mut().unwrap().extend([
        json!({"id":"actor","name":"Actor"}),
        json!({"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[10,0.2,10]}}),
        json!({"id":"wall","name":"Wall","transform":{"translation":[0,1,-1.5],"scale":[4,2,0.2]}}),
    ]);
    geometry["character"] = json!({
        "actor":"actor","movement_basis":"camera_yaw","facing":"camera_yaw",
        "camera":{"yaw":-std::f32::consts::FRAC_PI_2},
        "colliders":[{"entity":"floor"},{"entity":"wall"}]
    });
    let project = Project::read_with_assets(&root(), serde_json::to_vec(&manifest)?.as_slice())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let right =
        serde_json::from_value(json!({"held":[Action::MoveRight],"pressed":[],"released":[]}))?;
    for tick in 1..=60 {
        scene.apply_input(&right)?;
        scene.advance_simulation(time(tick))?;
        if tick == 1 {
            assert_eq!(scene.animation_machine_state("arm-a").unwrap().0, "Strafe");
        }
    }
    let [x, _, z] = scene.character_snapshot().unwrap().feet;
    assert!(x.abs() < 0.01 && (-1.4..-0.4).contains(&z), "{x}, {z}");
    assert_eq!(scene.animation_machine_state("arm-a").unwrap().0, "Idle");
    Ok(())
}

#[test]
fn animator_samples_resolved_controller_movement_on_the_same_tick() -> Result<()> {
    let mut manifest: Value = serde_json::from_slice(&source()?)?;
    let geometry = &mut manifest["scenes"][0]["geometry"];
    let horizontal = |comparison| {
        json!({"type": "controller_speed", "speed": "horizontal",
        "comparison": comparison, "meters_per_second": 0.2})
    };
    let grounded = |grounded| json!({"type": "controller_grounded", "grounded": grounded});
    let machine = json!({
        "type": "zeph/animation-state-machine", "version": 1, "fields": {
            "initial": "Rest", "states": [
                {"name": "Rest", "clip": "Wide Sweep", "looping": true},
                {"name": "Move", "clip": "Counter Signal", "looping": true},
                {"name": "Descend", "clip": "Wide Sweep", "looping": true}
            ], "transitions": [
                {"from": "Rest", "to": "Move", "when": grounded(true), "also": [horizontal("above")]},
                {"from": "Move", "to": "Rest", "when": grounded(true), "also": [horizontal("at_or_below")]},
                {"from": "Move", "to": "Descend", "when": grounded(false), "also": [
                    {"type": "controller_speed", "speed": "vertical", "comparison": "at_or_below", "meters_per_second": -0.2}
                ]},
                {"from": "Descend", "to": "Rest", "when": grounded(true)}
            ]
        }
    });
    geometry["entities"][0]["parent"] = json!("rig");
    for i in 0..2 {
        geometry["entities"][i]["components"] = json!([machine]);
    }
    geometry["entities"].as_array_mut().unwrap().extend([
        json!({"id": "actor", "name": "Actor"}),
        json!({"id": "rig", "name": "Rig", "parent": "actor"}),
        json!({"id": "ledge", "name": "Ledge", "transform": {"translation": [0, -0.2, 0], "scale": [1.2, 0.2, 2]}}),
        json!({"id": "landing", "name": "Landing", "transform": {"translation": [4, -1.5, 0], "scale": [4, 0.2, 2]}}),
    ]);
    geometry["character"] = json!({
        "actor": "actor", "movement_basis": "world", "motor": {"jump_enabled": false},
        "colliders": [{"entity": "ledge"}, {"entity": "landing"}]
    });
    let project = Project::read_with_assets(&root(), serde_json::to_vec(&manifest)?.as_slice())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let step =
        |scene: &mut SceneRenderer, tick, held: &[Action], pressed: &[Action]| -> Result<()> {
            scene.apply_input(&serde_json::from_value(
                json!({"held": held, "pressed": pressed, "released": []}),
            )?)?;
            scene.advance_simulation(time(tick))
        };
    let state = |scene: &SceneRenderer, entity| scene.animation_machine_state(entity).unwrap().0;
    let controller = |scene: &SceneRenderer, entity: &str| {
        scene
            .inspect_animation_machine(entity, |snapshot| snapshot.controller)
            .unwrap()
    };
    step(&mut scene, 1, &[], &[Action::Jump])?;
    assert!(scene.character_snapshot().unwrap().grounded);
    assert_eq!(state(&scene, "arm-a"), "Rest");
    let idle = controller(&scene, "arm-a");
    assert_eq!(
        idle,
        Some(AnimationControllerSample::Spatial {
            grounded: true,
            auto_stepping: false,
            direction: None,
            horizontal_speed: 0.0,
            vertical_speed: 0.0,
        })
    );
    scene.apply_input(&serde_json::from_value(
        json!({"held": [Action::MoveRight], "pressed": [], "released": []}),
    )?)?;
    scene.advance_simulation(time(1))?;
    assert_eq!(controller(&scene, "arm-a"), idle);
    scene.advance_simulation(time(2))?;
    assert_eq!(state(&scene, "arm-a"), "Move");
    assert_eq!(state(&scene, "arm-b"), "Rest");
    assert!(matches!(
        controller(&scene, "arm-a"),
        Some(AnimationControllerSample::Spatial { grounded: true, horizontal_speed, .. })
            if horizontal_speed > 0.2
    ));
    assert_eq!(controller(&scene, "arm-b"), None);
    step(&mut scene, 3, &[], &[])?;
    assert_eq!(state(&scene, "arm-a"), "Rest");

    let mut descended = false;
    for tick in 4..=110 {
        let held = if descended {
            &[][..]
        } else {
            &[Action::MoveRight][..]
        };
        step(&mut scene, tick, held, &[])?;
        let actor = scene.character_snapshot().unwrap();
        let current = state(&scene, "arm-a");
        if current == "Descend" {
            assert!(!actor.grounded);
            assert!(matches!(
                controller(&scene, "arm-a"),
                Some(AnimationControllerSample::Spatial { grounded: false, vertical_speed, .. })
                    if vertical_speed <= -0.2
            ));
            descended = true;
        }
        if descended && actor.grounded {
            assert_eq!(actor.ground, Some("landing"));
            assert_eq!(current, "Rest");
            assert_eq!(state(&scene, "arm-b"), "Rest");
            return Ok(());
        }
    }
    anyhow::bail!("the controller did not both descend and land")
}
