use super::*;
use zeph_gameplay::GameplayValue;

#[cfg(feature = "luau")]
#[test]
fn script_visual_pointer_events_reject_invisible_targets_and_changed_scripts() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let source = root.join("assets/script/observe.luau");
    std::fs::create_dir_all(source.parent().unwrap())?;
    std::fs::write(&source, "return function() return {} end")?;
    std::fs::write(
        root.join("project.json"),
        br#"{
      "version":1,"title":"Pointer replay","default_scene":"main",
      "scenes":[{"id":"main","title":"Pointer replay","background":[0,0,0],
        "geometry":{"type":"entities","script_visual_pointer_events":true,"entities":[
          {"id":"listener","name":"Listener","components":[
            {"type":"zeph/luau-script","version":1,"fields":{"source":"script/observe"}}]},
          {"id":"beacon","name":"Beacon","visual":{"type":"cube"}}
        ]}}
    ]}"#,
    )?;
    let project = Project::load(root)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    assert!(scene.supports_action_replay(&project));
    assert!(scene.replay_visual_pointer(Some("listener")).is_err());
    scene.replay_visual_pointer(Some("beacon"))?;
    let mut recorder = Recorder::live(&project, &scene, 0)?;
    recorder.live_scene_step(InputFrame::default(), &scene)?;
    let tape = recorder.finish();
    let mut original = SceneRenderer::new(&project, 0)?;
    Recording::parse(&tape.encode()?)?.run(&project, 0, &mut original, [960.0, 600.0])?;

    std::fs::write(&source, "return function() return {} end -- changed source")?;
    let changed = Project::load(root)?;
    let mut replay = SceneRenderer::new(&changed, 0)?;
    assert!(
        tape.run(&changed, 0, &mut replay, [960.0, 600.0])
            .unwrap_err()
            .to_string()
            .contains("differs from the recording")
    );
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn script_visual_pointer_events_record_a_prefab_that_retires_during_enter() -> Result<()> {
    record_pointer_target_retired_during_enter(serde_json::json!({"visual":{"type":"cube"}}))
}

#[cfg(feature = "luau")]
#[test]
fn pointer_area_replay_records_an_invisible_prefab_that_retires_during_enter() -> Result<()> {
    record_pointer_target_retired_during_enter(serde_json::json!({"components":[
        {"type":"zeph/pointer-area","version":1,"fields":{}}
    ]}))
}

#[cfg(feature = "luau")]
fn record_pointer_target_retired_during_enter(mut member: serde_json::Value) -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let source = root.join("assets/script/observe.luau");
    std::fs::create_dir_all(source.parent().unwrap())?;
    std::fs::write(
        &source,
        r#"--@property {"name":"target","type":"prefab","default":null}
local instance
return function(tick, _, _, _, gameplay)
    local event = gameplay.visual_pointer_events[1]
    if tick == 1 then
        instance = assert(world.spawn(script.target, {x=0,y=0,z=0}))
    elseif tick == 2 then
        assert(event.phase == 'entered' and event.entity:translation())
        assert(world.despawn(instance))
    elseif tick == 3 then
        assert(event.phase == 'exited' and event.entity == nil)
        return {}, {values={observed="Retired"}}
    end
    return {}
end
"#,
    )?;
    member["id"] = "beacon".into();
    member["name"] = "Beacon".into();
    let manifest = serde_json::json!({
      "version":1,"title":"Pointer replay","default_scene":"main",
      "prefabs":{"target":{"version":1,"entities":[member]}},
      "scenes":[{"id":"main","title":"Pointer replay","background":[0,0,0],
        "geometry":{"type":"entities","script_visual_pointer_events":true,"gameplay_values":{"observed":"Idle"},"entities":[
          {"id":"listener","name":"Listener","components":[
            {"type":"zeph/luau-script","version":1,"fields":{"source":"script/observe",
              "script_property/script/observe/target":{"type":"prefab","value":"target"}}}]}
        ]}}
    ]});
    std::fs::write(root.join("project.json"), serde_json::to_vec(&manifest)?)?;
    let project = Project::load(root)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut recorder = Recorder::live(&project, &scene, 0)?;
    advance_replay_tick(&mut scene, 0)?;
    recorder.live_scene_step(InputFrame::default(), &scene)?;
    scene.replay_spawned_visual_pointer(1, 1)?;
    advance_replay_tick(&mut scene, 1)?;
    assert!(scene.replay_spawned_visual_pointer(1, 1).is_err());
    recorder.live_scene_step(InputFrame::default(), &scene)?;
    scene.replay_visual_pointer(None)?;
    advance_replay_tick(&mut scene, 2)?;
    recorder.live_scene_step(InputFrame::default(), &scene)?;

    assert_eq!(scene.entity_script_fault("listener"), None);
    assert_eq!(
        scene.gameplay_values().unwrap()["observed"],
        GameplayValue::Text("Retired".into())
    );
    let tape = recorder.finish();
    assert!(matches!(
        tape.events.as_slice(),
        [
            TimedRuntimeInput {
                tick: 1,
                input: RuntimeInput::SpawnedVisualPointerTarget {
                    instance: 1,
                    member: 1
                }
            },
            TimedRuntimeInput {
                tick: 2,
                input: RuntimeInput::VisualPointerTarget { target: None }
            },
        ]
    ));
    let mut replay = SceneRenderer::new(&project, 0)?;
    tape.run(&project, 0, &mut replay, [960.0, 600.0])?;
    assert_eq!(replay.entity_script_fault("listener"), None);
    assert_eq!(
        replay.gameplay_values().as_deref(),
        scene.gameplay_values().as_deref()
    );
    Ok(())
}

#[test]
fn shared_pointer_graph_changes_invalidate_recordings() -> Result<()> {
    let mut source = serde_json::json!({
        "version":1,"title":"Replay","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"actor","name":"Actor","visual":{"type":"cube"},
                "components":[{"type":"zeph/behavior-state-machine","version":1,
                    "fields":{"graph":"behavior-graph/notice"}}]}]}}],
        "behavior_graphs":{"behavior-graph/notice":{
            "initial":"Idle","states":[{"name":"Idle"},{"name":"Reading"},{"name":"Talking"}],
            "transitions":[{"from":"Idle","to":"Reading","when":{"type":"pointer_over_visual"}}]
        }}
    });
    let read = |s: &serde_json::Value| Project::read_manifest(serde_json::to_vec(s)?.as_slice());
    let project = read(&source)?;
    let original = SceneRenderer::new(&project, 0)?;
    let tape = Recorder::new(&project, &original, 0, 1, None)?.finish();
    source["behavior_graphs"]["behavior-graph/notice"]["transitions"][0]["to"] = "Talking".into();
    let changed = read(&source)?;
    let mut replay = SceneRenderer::new(&changed, 0)?;
    let error = tape
        .run(&changed, 0, &mut replay, [960.0, 600.0])
        .unwrap_err();
    assert!(error.to_string().contains("differs from the recording"));
    Ok(())
}

#[test]
fn recording_replays_visual_pointer_enter_and_clear_without_drawing() -> Result<()> {
    let project = Project::read_manifest(
        br#"{
          "version":1,"title":"Pointer tape","default_scene":"input","scenes":[{
            "id":"input","title":"Pointer tape","background":[0,0,0],
            "geometry":{"type":"entities",
              "gameplay_values":{"phase":"Idle"},
              "entities":[{"id":"actor","name":"Actor","visual":{"type":"cube"},
                "components":[{"type":"zeph/behavior-state-machine","version":1,"fields":{
                  "initial":"Idle","states":[{"name":"Idle"},{"name":"Over"},
                  {"name":"Cleared","on_enter":[{"variable":"phase","value":"Cleared"}]}],
                  "transitions":[
                    {"from":"Idle","to":"Over","when":{"type":"pointer_over_visual"}},
                    {"from":"Over","to":"Cleared","when":{"type":"pointer_outside_visual"}}
                  ]
                }}]
              }]
            }
          }]
        }"#
        .as_slice(),
    )?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut recorder = Recorder::live(&project, &scene, 0)?;
    for (tick, target) in [None, Some("actor"), Some("actor"), None, None]
        .into_iter()
        .enumerate()
    {
        scene.replay_visual_pointer(target)?;
        let frame = InputFrame::default();
        scene.apply_action_input(&frame)?;
        advance_replay_tick(&mut scene, tick as u32)?;
        recorder.live_scene_step(frame, &scene)?;
    }

    let status = scene.behavior_machine_status("actor").unwrap();
    assert_eq!(status, ("Cleared".into(), 1));
    assert_eq!(
        scene.gameplay_values().unwrap()["phase"],
        GameplayValue::Text("Cleared".into())
    );
    let bytes = recorder.finish().encode()?;
    let tape = Recording::parse(&bytes)?;
    assert!(matches!(
        tape.events.as_slice(),
        [
            TimedRuntimeInput { tick: 1, input: RuntimeInput::VisualPointerTarget { target: Some(id) }},
            TimedRuntimeInput { tick: 3, input: RuntimeInput::VisualPointerTarget { target: None }},
        ] if id == "actor"
    ));
    let mut playback = SceneRenderer::new(&project, 0)?;
    tape.run(&project, 0, &mut playback, [960.0, 600.0])?;
    assert_eq!(playback.behavior_machine_status("actor").unwrap(), status);
    assert_eq!(
        playback.gameplay_values().as_deref(),
        scene.gameplay_values().as_deref()
    );

    let mut older: serde_json::Value = serde_json::from_slice(&bytes)?;
    older.as_object_mut().unwrap().remove("events");
    let tape = Recording::parse(&serde_json::to_vec(&older)?)?;
    let mut neutral = SceneRenderer::new(&project, 0)?;
    tape.run(&project, 0, &mut neutral, [960.0, 600.0])?;
    assert_eq!(
        neutral.behavior_machine_status("actor"),
        Some(("Idle".into(), 5))
    );
    Ok(())
}
