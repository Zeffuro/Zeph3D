use std::{path::Path, time::Duration};

use anyhow::Result;
use serde_json::json;
use zeph_scene::{
    Runtime, Visual,
    physics::{ContactKind, SceneContact},
};

use crate::{Geometry, Project};

const SCENE_ID: &str = "physics-collision-layers";

#[test]
fn showcase_collision_layers_filter_contacts_and_preserve_ids_after_layer_metadata_edits()
-> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    assert_collision_layers_replay(&project)?;

    let mut manifest = json!({
        "version": 1,
        "title": "Collision layers check",
        "default_scene": SCENE_ID,
        "collision_layers": project.collision_layers(),
        "scenes": [&project.scenes[project.scene_index(Some(SCENE_ID))?]]
    });
    let layers = manifest["collision_layers"].as_array_mut().unwrap();
    layers.reverse();
    for (layer, name) in layers.iter_mut().zip(["Detection", "Mover", "Platform"]) {
        layer["name"] = json!(name);
    }
    let renamed = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    assert_collision_layers_replay(&renamed)?;

    manifest["scenes"][0]["geometry"]["bodies"][0]["filter"]["mask"] = json!(["world/unknown"]);
    let error = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice()).unwrap_err();
    assert!(format!("{error:#}").contains("world/unknown"), "{error:#}");
    Ok(())
}

fn assert_collision_layers_replay(project: &Project) -> Result<()> {
    let scene = &project.scenes[project.scene_index(Some(SCENE_ID))?];
    let Geometry::Physics3d(scene) = &scene.geometry else {
        panic!("expected 3D physics scene");
    };
    let mut runtime = Runtime::default();
    scene.spawn(&mut runtime, project.collision_layers())?;
    runtime.advance_current_pose(Duration::ZERO)?;

    // The left lane has a solid floor and trigger. The right shelf rejects the player.
    let [floor, trigger, left_player, shelf, catcher, right_player] =
        runtime.with_render_world(|world| {
            std::array::from_fn(|index| {
                world
                    .instances()
                    .iter()
                    .find(|instance| instance.visual == Visual::Collider(index as u32))
                    .unwrap()
                    .entity
            })
        });
    let events = replay_contacts(&mut runtime)?;
    let pair_matches = |actual, a, b| actual == [a, b] || actual == [b, a];
    let event_tick = |a, b, kind| {
        events
            .iter()
            .find(|event| event.kind == kind && pair_matches(event.entities, a, b))
            .map(|event| event.tick)
            .unwrap_or_else(|| panic!("missing {kind:?} for {a:?} and {b:?}"))
    };
    let enter = event_tick(trigger, left_player, ContactKind::Started);
    let exit = event_tick(trigger, left_player, ContactKind::Stopped);
    let land = event_tick(floor, left_player, ContactKind::Started);
    assert!(enter < exit && exit < land, "{enter}, {exit}, {land}");
    assert!(
        events
            .iter()
            .all(|event| !pair_matches(event.entities, shelf, right_player)),
        "the right shelf rejected the player but reported a contact"
    );
    event_tick(catcher, right_player, ContactKind::Started);

    runtime.with_render_world(|world| {
        assert_eq!(world.tick(), 90);
        let y = |entity| {
            world
                .instances()
                .iter()
                .find(|instance| instance.entity == entity)
                .unwrap()
                .transform
                .w_axis
                .y
        };
        assert!((-0.06..=0.02).contains(&y(left_player)));
        assert!((-0.77..=-0.67).contains(&y(right_player)));
    });
    Ok(())
}

#[test]
fn authored_2d_collision_filters_distinguish_omitted_and_empty_lists() -> Result<()> {
    let floor = json!({
        "kind": "static",
        "position": [0.0, -1.0],
        "collider": { "type": "box", "half_extents": [2.4, 0.15] },
        "color": [0.5, 0.5, 0.5],
        "filter": { "membership": ["world/floor"], "mask": ["world/player"] }
    });
    let filters = [
        json!({ "membership": ["world/player"] }),
        json!({ "mask": ["world/floor"] }),
        json!({ "membership": [], "mask": ["world/floor"] }),
        json!({ "membership": ["world/player"], "mask": [] }),
    ];
    let mut bodies = vec![floor];
    for (x, filter) in [-1.5, -0.5, 0.5, 1.5].into_iter().zip(filters) {
        bodies.push(json!({
            "position": [x, 0.9],
            "collider": { "type": "ball", "radius": 0.18 },
            "color": [1.0, 0.7, 0.2],
            "filter": filter
        }));
    }
    let manifest = json!({
        "version": 1,
        "title": "2D filters",
        "default_scene": "filters-2d",
        "collision_layers": [
            { "id": "world/floor", "name": "Floor" },
            { "id": "world/player", "name": "Player" }
        ],
        "scenes": [{
            "id": "filters-2d",
            "title": "2D filters",
            "background": [0.0, 0.0, 0.0],
            "geometry": { "type": "physics_2d", "gravity": [0.0, -9.81], "bodies": bodies }
        }]
    });
    let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let Geometry::Physics2d(scene) = &project.scenes[0].geometry else {
        panic!("expected 2D physics scene");
    };
    let mut runtime = Runtime::default();
    scene.spawn(&mut runtime, project.collision_layers())?;
    let events = replay_contacts(&mut runtime)?;
    runtime.with_render_world(|world| {
        let body = |index| {
            world
                .instances()
                .iter()
                .find(|instance| instance.visual == Visual::Collider(index))
                .unwrap()
        };
        let floor = body(0);
        for (index, should_land) in [(1, true), (2, true), (3, false), (4, false)] {
            let ball = body(index);
            let touched_floor = events.iter().any(|event| {
                event.kind == ContactKind::Started
                    && event.entities.contains(&floor.entity)
                    && event.entities.contains(&ball.entity)
            });
            let y = ball.transform.w_axis.y;
            assert_eq!(touched_floor, should_land, "body {index}");
            if should_land {
                assert!((-0.71..=-0.63).contains(&y), "body {index} at {y}");
            } else {
                assert!(y < -1.5, "body {index} at {y}");
            }
        }
    });
    Ok(())
}

fn replay_contacts(runtime: &mut Runtime) -> Result<Vec<SceneContact>> {
    let mut events = Vec::new();
    let mut elapsed = Duration::ZERO;
    for tick in 1..=90 {
        let next = Duration::from_nanos((tick * 1_000_000_000_u64).div_ceil(60));
        runtime.advance_current_pose(next - elapsed)?;
        runtime.with_physics_contacts(|contacts| events.extend_from_slice(contacts));
        elapsed = next;
    }
    Ok(events)
}
