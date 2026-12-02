use super::*;
use crate::action_replay::advance_replay_tick;
use serde_json::{Value, json};
use zeph_input::{Key, Router};

fn project(rows: Value) -> Result<Project> {
    let manifest = json!({"version":1,"title":"Drop","default_scene":"main","scenes":[{
        "id":"main","title":"Drop","background":[0,0,0],"projection":"orthographic",
        "geometry":{"type":"entities","entities":rows}
    }]});
    Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
}

fn world_pose(renderer: &SceneRenderer, name: &str) -> glam::Mat4 {
    let (id, _) = renderer
        .authored_geometry
        .as_ref()
        .unwrap()
        .entities()
        .find(|(_, id)| *id == name)
        .unwrap();
    renderer
        .runtime
        .as_ref()
        .unwrap()
        .extracted_transform(id)
        .unwrap()
}

#[test]
fn rigid_body_2d_box_rotates_in_a_reflected_branch_and_circle_settles_without_input() -> Result<()>
{
    let project = project(json!([
        {"id":"floor","name":"Floor","components":[{"type":"zeph/box-collider-2d","version":1,"fields":{"width":20,"height":1}}]},
        {"id":"anchor","name":"Anchor","transform":{"translation":[-2,3,0.2],"rotation_degrees":[0,0,28],"scale":[-1,1,1]}},
        {"id":"box","name":"Box","parent":"anchor","components":[{"type":"zeph/rigid-body-2d","version":1},
            {"type":"zeph/box-collider-2d","version":1,"fields":{"width":2,"height":0.5}}]},
        {"id":"visual","name":"Visual","parent":"box","visual":{"type":"cube"},"transform":{"translation":[0.5,0,0]}},
        {"id":"circle","name":"Circle","transform":{"translation":[3,4,0]},"components":[{"type":"zeph/rigid-body-2d","version":1},
            {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.5,"offset_y":0.25}}]},
        {"id":"floating","name":"Floating","transform":{"translation":[0,6,0]},"components":[{"type":"zeph/rigid-body-2d","version":1,"fields":{"gravity_scale":0}},
            {"type":"zeph/circle-collider-2d","version":1}]},
        {"id":"sensor","name":"Sensor","transform":{"translation":[3,2.4,0]},"components":[{"type":"zeph/box-collider-2d","version":1,"fields":{"sensor":true,"height":0.1}}]}
    ]))?;
    assert!(project.scene_uses_action_input(0));
    let mut scene = SceneRenderer::new(&project, 0)?;
    let initial: Vec<_> = scene
        .physics_2d_snapshot()
        .unwrap()
        .bodies
        .into_iter()
        .map(|body| (body.entity.to_owned(), body.position))
        .collect();
    assert_eq!(initial.len(), 3);
    let mut contacts = Vec::new();
    for tick in 0..180 {
        scene.apply_input(&Default::default())?;
        advance_replay_tick(&mut scene, tick)?;
        contacts.extend_from_slice(scene.physics_2d_snapshot().unwrap().sensor_events);
    }
    let body = world_pose(&scene, "box");
    let visual = world_pose(&scene, "visual");
    assert!((body.w_axis.y - 0.75).abs() < 0.015, "{body:?}");
    assert!(body.x_axis.y.abs() < 0.01 && body.x_axis.x < -0.99);
    assert!(
        visual
            .w_axis
            .truncate()
            .abs_diff_eq(body.transform_point3(Vec3::X * 0.5), 1e-5)
    );
    assert!((body.w_axis.z - 0.2).abs() < 1e-5);
    assert!((world_pose(&scene, "circle").w_axis.y - 0.75).abs() < 0.015);
    assert_eq!(world_pose(&scene, "floating").w_axis.y, 6.0);
    assert_eq!(world_pose(&scene, "floor").w_axis.y, 0.0);
    assert_eq!(contacts.len(), 2);
    assert!(
        contacts
            .iter()
            .all(|edge| edge.sensor == "sensor" && edge.body == "circle")
    );
    let restarted = SceneRenderer::new(&project, 0)?;
    let reset = restarted.physics_2d_snapshot().unwrap();
    for ((name, position), after) in initial.iter().zip(reset.bodies) {
        assert_eq!((name.as_str(), *position), (after.entity, after.position));
    }
    Ok(())
}

#[test]
fn rigid_body_2d_fast_small_circle_lands_on_thin_floor() -> Result<()> {
    let project = project(json!([
        {"id":"floor","name":"Floor","components":[{"type":"zeph/box-collider-2d","version":1,"fields":{"width":2,"height":0.02}}]},
        {"id":"prop","name":"Prop","transform":{"translation":[0,3,0]},"components":[{"type":"zeph/rigid-body-2d","version":1,"fields":{"gravity_scale":8}},
            {"type":"zeph/circle-collider-2d","version":1,"fields":{"radius":0.025}}]}
    ]))?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    for tick in 0..90 {
        scene.apply_input(&Default::default())?;
        advance_replay_tick(&mut scene, tick)?;
    }
    let height = world_pose(&scene, "prop").w_axis.y;
    assert!((height - 0.035).abs() < 0.01, "{height}");
    Ok(())
}

#[test]
fn rigid_body_2d_resting_on_character_does_not_break_next_character_move() -> Result<()> {
    let project = project(json!([
        {"id":"player","name":"Player","components":[{"type":"zeph/character-body-2d","version":1},
            {"type":"zeph/box-collider-2d","version":1},{"type":"zeph/top-down-movement","version":1}]},
        {"id":"prop","name":"Prop","transform":{"translation":[0,2,0]},"components":[{"type":"zeph/rigid-body-2d","version":1},
            {"type":"zeph/box-collider-2d","version":1}]}
    ]))?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut router = Router::new(project.input_map())?;
    for tick in 0..120 {
        if tick == 60 {
            assert!((world_pose(&scene, "prop").w_axis.y - 1.0).abs() < 0.02);
            router.keyboard_button(Key::D, true, Default::default())?;
        }
        scene.apply_action_input(&router.next_tick())?;
        advance_replay_tick(&mut scene, tick)?;
    }
    assert!(world_pose(&scene, "player").w_axis.x > 3.9);
    assert!(world_pose(&scene, "prop").w_axis.y < 0.0);
    Ok(())
}
