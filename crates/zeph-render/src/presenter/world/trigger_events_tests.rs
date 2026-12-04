use std::fs;

use anyhow::Result;
use serde_json::{Value, json};
use zeph_input::PlayerActions;

use crate::{Project, SceneRenderer, action_replay::advance_replay_tick};

#[test]
fn runtime_trigger_events_report_planar_and_spatial_rigid_participants() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("watch.luau"),
        r#"
        local entries, exits = 0, 0
        local participants = {}
        return function(_, _, _, _, gameplay)
            for _, event in ipairs(gameplay.triggers) do
                assert(event.trigger == "gate")
                assert(event.trigger_entity:translation().y == 0)
                local who = assert(event.actor)
                local side = if who:translation().x < 0 then "left" else "right"
                if event.phase == "entered" then
                    assert(participants[side] == nil)
                    participants[side] = who
                    entries += 1
                else
                    assert(event.phase == "exited" and participants[side] == who)
                    exits += 1
                end
            end
            return {{1,entries,exits,0}}
        end
    "#,
    )?;
    let make_scene = |planar: bool| {
        let body = if planar {
            "zeph/rigid-body-2d"
        } else {
            "zeph/rigid-body-3d"
        };
        let collider = if planar {
            json!({"type":"zeph/box-collider-2d","version":1,"fields":{"width":0.4,"height":0.4}})
        } else {
            json!({"type":"zeph/box-collider-3d","version":1})
        };
        let sensor = if planar {
            json!({"type":"zeph/box-collider-2d","version":1,"fields":{"width":4.0,"height":0.5,"sensor":true}})
        } else {
            json!({"type":"zeph/box-trigger-3d","version":1})
        };
        let falling = |id, x| {
            json!({"id":id,"name":id,
            "transform":{"translation":[x,2.0,0],"scale":[0.25,0.25,0.25]},
            "components":[collider,{"type":body,"version":1}]} )
        };
        json!({"id":if planar {"planar"} else {"spatial"},"title":"Sensor","background":[0,0,0],
            "projection":if planar {"orthographic"} else {"perspective"},
            "geometry":{"type":"entities","entities":[
                {"id":"watcher","name":"Watcher","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{"source":"script/watch"}}]},
                {"id":"gate","name":"Gate","transform":{"scale":[2.0,0.5,1.0]},
                 "components":[sensor]},
                falling("left", -1.0),
                falling("right", 1.0)
            ]}
        })
    };
    let scenes: [Value; 2] = [make_scene(true), make_scene(false)];
    let manifest = json!({"version":1,"title":"Trigger participants","default_scene":"planar",
        "scenes":scenes});
    fs::write(root.path().join("project.json"), manifest.to_string())?;
    let project = Project::load(root.path())?;
    for (index, id) in ["planar", "spatial"].into_iter().enumerate() {
        let mut scene = SceneRenderer::new(&project, index)?;
        assert!(scene.requires_synchronized_actor_ticks());
        for tick in 0..65 {
            scene.apply_input(&PlayerActions::default())?;
            advance_replay_tick(&mut scene, tick)?;
            assert_eq!(
                scene.entity_script_fault("watcher"),
                None,
                "{id}, tick {tick}"
            );
        }
        assert!(
            scene
                .authored_translations()
                .any(|(name, position)| { name == "watcher" && position == [2., 2., 0.] }),
            "{id} did not deliver both entry and exit events",
        );
    }
    Ok(())
}
