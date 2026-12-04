use super::*;

#[test]
fn spawned_bone_triggers_follow_each_copy_and_report_retirement() -> Result<()> {
    let root = tempfile::tempdir()?;
    let asset = write_sliding_rig(root.path())?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("spawn.luau"),
        r#"--!strict
--@property {"name":"rig","type":"prefab","default":null}
local first, second, replacement, retired_sensor
local enters, exits, retired = 0, 0, 0
local function sensor(instance)
    return assert(assert(assert(instance):child(1)):child(1))
end
return function(tick, _, _, _, gameplay)
    if tick == 2 then
        first = assert(world.spawn(script.rig, {x=0,y=0,z=0}))
    elseif tick == 14 then
        second = assert(world.spawn(script.rig, {x=12,y=0,z=0}))
    elseif tick == 22 then
        retired_sensor = sensor(first)
        assert(world.despawn(assert(first)))
    elseif tick == 41 then
        replacement = assert(world.spawn(script.rig, {x=0,y=0,z=0}))
    end
    if tick > 22 then assert(assert(retired_sensor):translation() == nil) end
    for _, contact in ipairs(gameplay.triggers) do
        local actor = assert(contact.actor)
        local x = assert(actor:translation()).x
        local trigger = contact.trigger_entity
        if contact.phase == "entered" then
            local instance = if x > 10 then second elseif tick < 41 then first else replacement
            assert(trigger == sensor(instance))
            enters += 1
        else
            assert(contact.phase == "exited")
            if trigger == nil then
                assert(x < 10 and tick > 22 and tick < 41)
                retired += 1
            else
                assert(trigger == sensor(if x > 10 then second else replacement))
            end
            exits += 1
        end
    end
    return {{1,enters,exits,retired}}
end
"#,
    )?;

    for character_hosted in [false, true] {
        let receiver = |name, x| {
            json!({"id":name,"name":name,"transform":{"translation":[x,0,0],"scale":[2,0.25,0.25]},
                "components":[{"type":"zeph/box-collider-3d","version":1},
                 {"type":"zeph/rigid-body-3d","version":1,"fields":{"gravity_scale":0}}]})
        };
        let mut world = json!({
            "type":"entities","gameplay_values":{"score":0},"entities":[
                {"id":"listener","name":"Listener","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{"source":"script/spawn",
                     "script_property/script/spawn/rig":{"type":"prefab","value":"rig"}}}]},
                receiver("local", 3), receiver("remote", 15)
            ]
        });
        if character_hosted {
            world["character"] = json!({"actor":"observer","colliders":[]});
            world["entities"].as_array_mut().unwrap().push(json!({
                "id":"observer","name":"Observer","transform":{"translation":[-30,0,0]} }));
        }
        let mut rig = json!({"id":"rig","name":"Rig","visual":{"type":"skinned","asset":asset,
            "playback":{"looping":false}}});
        if character_hosted {
            rig["components"] = json!([{"type":"zeph/animation-state-machine","version":1,"fields":{
                "initial":"Sweep","states":[{"name":"Sweep","clip":"Slide","looping":false}]
            }}]);
        }
        let manifest = json!({
            "version":1,"title":"Spawned Bone Trigger","default_scene":"room",
            "prefabs":{"rig":{"version":1,"entities":[
                rig,
                {"id":"sensor","name":"Sensor","parent":"rig","transform":{"scale":[0.5,0.5,0.5]},
                 "components":[{"type":"zeph/bone-trigger-3d","version":1,"fields":{
                   "joint":"Slide Joint","window":{"clip":"Slide","start_seconds":0.25,"end_seconds":0.5},
                   "connections":[{"event":"entered","variable":"score","once":true,
                      "action":{"type":"add_integer","amount":1}},
                     {"event":"exited","variable":"score","action":{"type":"add_integer","amount":10}}]
                }}]}
            ]}},
            "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":world}]
        });
        fs::write(root.path().join("project.json"), manifest.to_string())?;
        let project = Project::load(root.path())?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        assert!(scene.requires_synchronized_actor_ticks());
        let mut events = Vec::new();
        for tick in 0..79 {
            scene.apply_action_input(&InputFrame::default())?;
            advance_replay_tick(&mut scene, tick)?;
            assert_eq!(scene.entity_script_fault("listener"), None, "tick {tick}");
            let contacts: Vec<_> = if let Some(host) = scene.character.as_deref() {
                host.rigid_bone_trigger_events().collect()
            } else {
                scene
                    .standalone_physics_3d
                    .as_deref()
                    .unwrap()
                    .rigid_bone_trigger_events()
                    .collect()
            };
            events.extend(
                contacts
                    .into_iter()
                    .map(|(name, phase)| (tick, name.to_owned(), phase)),
            );
        }
        use CharacterTriggerPhase::{Entered, Exited};
        assert_eq!(
            events
                .iter()
                .map(|(tick, _, phase)| (*tick, *phase))
                .collect::<Vec<_>>(),
            [
                (17, Entered),
                (22, Exited),
                (29, Entered),
                (44, Exited),
                (56, Entered),
                (71, Exited)
            ],
            "character host: {character_hosted}"
        );
        for [start, end] in events.as_chunks::<2>().0 {
            assert_eq!(start.1, end.1);
        }
        assert_ne!(events[0].1, events[2].1);
        assert_ne!(events[0].1, events[4].1);
        assert_ne!(events[2].1, events[4].1);
        assert_eq!(scene.gameplay_integer_snapshot().unwrap()["score"], 33);
        assert!(
            scene
                .authored_translations()
                .any(|(name, p)| name == "listener" && p == [3., 3., 1.])
        );
    }
    Ok(())
}
