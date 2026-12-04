use std::fs;

use anyhow::Result;
use serde_json::json;
use zeph_input::{Context, InputFrame};

use crate::{
    Project, SceneRenderer,
    action_replay::{Recorder, Recording, advance_replay_tick},
};

#[test]
fn moving_platform_ray_tracks_collision_and_translation_on_each_replayed_tick() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("platform-ray.luau"),
        r#"
        local origin, down = {x=0,y=5,z=0}, {x=0,y=-1,z=0}
        return function(tick)
            local hit = assert(physics.raycast3d(origin, down, 8))
            local center = assert(hit.entity:translation()).y
            local expected = 1 + 0.75 * math.sin(tick * math.pi / 30)
            assert(math.abs(center - expected) < 0.0001, "platform was sampled on another tick")
            assert(math.abs(hit.position.y - center - 0.25) < 0.0001)
            assert(math.abs(hit.distance + hit.position.y - origin.y) < 0.0001)
            return {{1,tick,center,hit.position.y}}
        end
        "#,
    )?;
    let manifest = json!({
        "version":1,"title":"Moving platform rays","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"probe","name":"Probe","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{"source":"script/platform-ray"}}]},
                {"id":"platform","name":"Platform","transform":{"translation":[0,1,0],"scale":[1,0.25,1]}},
                {"id":"player","name":"Player","transform":{"translation":[4,0.02,0]}},
                {"id":"floor","name":"Floor","transform":{"translation":[4,-0.25,0],"scale":[1.5,0.25,1.5]}}
            ],"character":{"actor":"player","colliders":[
                {"entity":"floor"},
                {"entity":"platform","motion":{"axis":[0,1,0],"amplitude":0.75,"period_seconds":1}}
            ]}
        }}]
    });
    fs::write(root.path().join("project.json"), manifest.to_string())?;
    let project = Project::load(root.path())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut recorder = Recorder::new(&project, &scene, 0, 4, None)?;
    let probe_position = |scene: &SceneRenderer| -> [f32; 3] {
        scene
            .authored_translations()
            .find(|(name, _)| *name == "probe")
            .unwrap()
            .1
    };
    assert!(scene.requires_synchronized_actor_ticks());
    for (tick, context) in [
        Context::Gameplay,
        Context::Menu,
        Context::Menu,
        Context::Gameplay,
    ]
    .into_iter()
    .enumerate()
    {
        let frame = InputFrame {
            context,
            ..Default::default()
        };
        scene.apply_action_input(&frame)?;
        advance_replay_tick(&mut scene, tick as u32)?;
        assert_eq!(scene.entity_script_fault("probe"), None);
        assert_eq!(probe_position(&scene)[0], (tick + 1) as f32);
        recorder.push_frame(tick as u32, frame);
    }

    let tape = Recording::parse(&recorder.finish().encode()?)?;
    let mut replayed = SceneRenderer::new(&project, 0)?;
    assert_eq!(
        tape.run_elapsed(&project, 0, &mut replayed, [640., 480.])?,
        4
    );
    assert_eq!(replayed.entity_script_fault("probe"), None);
    assert_eq!(probe_position(&replayed), probe_position(&scene));
    Ok(())
}
