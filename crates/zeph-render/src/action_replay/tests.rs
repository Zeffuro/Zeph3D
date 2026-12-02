use super::*;
use zeph_gameplay::GameplayValue;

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
