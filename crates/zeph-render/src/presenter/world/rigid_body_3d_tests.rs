use glam::{Mat3, Mat4, Quat};
use serde_json::{Value, json};
use zeph_rhi::Extent;
use zeph_scene::FIXED_HZ;

use super::*;
use crate::action_replay::advance_replay_tick;

fn project(geometry: Value, indexed: bool) -> Result<Project> {
    let manifest = json!({
        "version":1,"title":"Drop 3D","default_scene":"main","scenes":[{
            "id":"main","title":"Drop 3D","background":[0,0,0],
            "source_mesh_coordinates":indexed,"geometry":geometry
        }]
    });
    Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
}

fn pose(scene: &SceneRenderer, name: &str) -> Mat4 {
    let (id, _) = scene
        .authored_geometry
        .as_ref()
        .unwrap()
        .entities()
        .find(|(_, id)| *id == name)
        .unwrap();
    scene
        .runtime
        .as_ref()
        .unwrap()
        .extracted_transform(id)
        .unwrap()
}

fn advance(scene: &mut SceneRenderer, ticks: std::ops::Range<u32>) -> Result<()> {
    for tick in ticks {
        scene.apply_action_input(&InputFrame::default())?;
        advance_replay_tick(scene, tick)?;
    }
    Ok(())
}

#[test]
fn rigid_body_3d_falls_and_tumbles_in_a_reflected_branch_without_editing_the_scene() -> Result<()> {
    let project = project(
        json!({"type":"entities","entities":[
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"rotation_degrees":[0,25,0],"scale":[10,0.2,6]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"parent","name":"Parent","transform":{"translation":[-2,4,0],"rotation_degrees":[0,0,25],"scale":[-2,2,2]}},
            {"id":"body","name":"Body","parent":"parent","transform":{"scale":[0.5,-0.25,0.35]},
             "components":[{"type":"zeph/rigid-body-3d","version":1},{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"visual","name":"Visual","parent":"body","visual":{"type":"cube"},
             "transform":{"translation":[0.4,0,0.3],"rotation_degrees":[0,10,20]}},
            {"id":"frozen","name":"Frozen","transform":{"translation":[3,4,0]},
             "components":[{"type":"zeph/rigid-body-3d","version":1,"fields":{"gravity_scale":0}},
                           {"type":"zeph/box-collider-3d","version":1}]},
            {"id":"staged","name":"Staged","transform":{"translation":[0,6,0]},
             "components":[{"type":"zeph/rigid-body-3d","version":1}]}
        ]}),
        false,
    )?;
    assert!(project.scene_supports_replay(0));
    let mut scene = SceneRenderer::new(&project, 0)?;
    scene.advance_simulation(Duration::ZERO)?;
    assert!(scene.requires_synchronized_actor_ticks());
    let initial = scene.rigid_body_3d_snapshot("body").unwrap();
    assert_eq!(initial.position, [-2.0, 4.0, 0.0]);
    let initial_rotation = Quat::from_array(initial.rotation);
    let initial_body = pose(&scene, "body");
    let child_local = initial_body.inverse() * pose(&scene, "visual");
    assert!(scene.rigid_body_3d_snapshot("staged").is_none());
    advance(&mut scene, 0..20)?;
    let during = scene.rigid_body_3d_snapshot("body").unwrap();
    assert!((3.42..3.49).contains(&during.position[1]), "{during:?}");
    assert!(during.velocity[1] < -3.1);
    advance(&mut scene, 20..180)?;
    let settled = scene.rigid_body_3d_snapshot("body").unwrap();
    assert!((0.47..0.53).contains(&settled.position[1]), "{settled:?}");
    assert!(
        Vec3::from_array(settled.velocity).length() < 0.025,
        "{settled:?}"
    );
    assert!(initial_rotation.angle_between(Quat::from_array(settled.rotation)) > 0.3);
    let body = pose(&scene, "body");
    let local = Vec3::from_array(scene.runtime_local_translation("body").unwrap());
    assert!(
        pose(&scene, "parent")
            .transform_point3(local)
            .abs_diff_eq(Vec3::from_array(settled.position), 1e-5)
    );
    assert_eq!(scene.runtime_local_translation("missing"), None);
    assert!(pose(&scene, "visual").abs_diff_eq(body * child_local, 2e-5));
    assert!(
        body.w_axis
            .truncate()
            .abs_diff_eq(Vec3::from_array(settled.position), 1e-5)
    );
    assert_eq!(
        scene.rigid_body_3d_snapshot("frozen").unwrap().position,
        [3.0, 4.0, 0.0]
    );
    assert_eq!(pose(&scene, "staged").w_axis.y, 6.0);
    assert_eq!(pose(&scene, "floor").w_axis.y, -0.2);

    let mut edit = SceneRenderer::authored(&project, 0)?;
    edit.advance_simulation(Duration::ZERO)?;
    assert_eq!(pose(&edit, "body"), initial_body);
    assert!(edit.rigid_bodies_3d_report().is_none());
    let restarted = SceneRenderer::new(&project, 0)?;
    assert_eq!(
        restarted.rigid_body_3d_snapshot("body").unwrap().position,
        [-2.0, 4.0, 0.0]
    );
    Ok(())
}

#[test]
fn rigid_body_3d_collides_with_the_legacy_moving_platform_in_the_motors_world() -> Result<()> {
    let project = project(
        json!({"type":"entities","entities":[
            {"id":"platform","name":"Moving platform","transform":{"scale":[1,0.2,1]}},
            {"id":"player","name":"Player","transform":{"translation":[4,0.02,0]}},
            {"id":"motor","name":"Motor","transform":{"translation":[6,0.02,0]},
             "components":[{"type":"zeph/character-motor-3d","version":1}]},
            {"id":"floor","name":"Floor","transform":{"translation":[5,-0.2,0],"scale":[3,0.2,3]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"body","name":"Body","transform":{"translation":[0,0.41,0],"scale":[0.2,0.2,0.2]},
             "components":[{"type":"zeph/rigid-body-3d","version":1},{"type":"zeph/box-collider-3d","version":1}]}
        ],"character":{"actor":"player","colliders":[
            {"entity":"platform","motion":{"axis":[0,1,0],"amplitude":0.55,"period_seconds":4}}
        ]}}),
        false,
    )?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    advance(&mut scene, 0..48)?;
    let platform_y = pose(&scene, "platform").w_axis.y;
    let body = scene.rigid_body_3d_snapshot("body").unwrap();
    assert!(
        platform_y > 0.5 && (body.position[1] - platform_y - 0.4).abs() < 0.035,
        "{platform_y} {body:?}"
    );
    assert_eq!(scene.character_snapshot().unwrap().ground, Some("floor"));
    assert!(scene.spatial_motor_snapshots().unwrap()[0].grounded);
    Ok(())
}

#[test]
fn rigid_body_3d_falling_wide_crates_do_not_abort_either_motor_path() -> Result<()> {
    let mut authored = json!({"type":"entities","entities":[
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[12,0.2,12]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"player","name":"Player","transform":{"translation":[-4,0.02,0]}},
            {"id":"motor","name":"Motor","transform":{"translation":[4,0.02,0]},
             "components":[{"type":"zeph/character-motor-3d","version":1}]},
            {"id":"nearby","name":"Nearby motor","transform":{"translation":[0,0.02,0]},
             "components":[{"type":"zeph/character-motor-3d","version":1}]},
            {"id":"left","name":"Left crate","transform":{"translation":[-4,4,0],"scale":[2,0.45,2]},
             "components":[{"type":"zeph/rigid-body-3d","version":1},{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"right","name":"Right crate","transform":{"translation":[4,4,0],"scale":[2,0.45,2]},
             "components":[{"type":"zeph/rigid-body-3d","version":1},{"type":"zeph/box-collider-3d","version":1}]}
        ],"character":{"actor":"player","colliders":[]}});
    let playable = project(authored.clone(), false)?;
    let mut scene = SceneRenderer::new(&playable, 0)?;
    advance(&mut scene, 0..120)?;
    let player = scene.character_snapshot().unwrap();
    assert_eq!(player.ground, Some("floor"));
    assert!(Vec3::from_array(player.feet).abs_diff_eq(Vec3::new(-4.0, 0.02, 0.0), 0.003));

    let motors = scene.spatial_motor_snapshots().unwrap();
    for (motor, x) in motors.iter().zip([4.0, 0.0]) {
        assert!(motor.grounded, "{motor:?}");
        assert!(Vec3::from_array(motor.feet).abs_diff_eq(Vec3::new(x, 0.02, 0.0), 0.003));
    }
    for name in ["left", "right"] {
        let body = scene.rigid_body_3d_snapshot(name).unwrap();
        assert!((0.42..0.48).contains(&body.position[1]), "{body:?}");
    }

    let mut input = zeph_input::Router::new(playable.input_map())?;
    input.keyboard_button(zeph_input::Key::R, true, Default::default())?;
    scene.apply_action_input(&input.next_tick())?;
    advance_replay_tick(&mut scene, 120)?;
    let reset = scene.character_snapshot().unwrap();
    assert_eq!(reset.respawns, 1);
    assert_eq!(reset.ground, Some("floor"));
    assert!(Vec3::from_array(reset.feet).abs_diff_eq(Vec3::new(-4.0, 0.02, 0.0), 0.003));
    assert!(scene.rigid_body_3d_snapshot("left").unwrap().position[1] < 0.48);
    advance(&mut scene, 121..123)?;
    assert_eq!(scene.character_snapshot().unwrap().respawns, 1);

    let restarted = SceneRenderer::new(&playable, 0)?;
    let initial = restarted.character_snapshot().unwrap();
    assert_eq!((initial.tick, initial.respawns), (0, 0));
    assert_eq!(
        restarted.rigid_body_3d_snapshot("left").unwrap().position[1],
        4.0
    );

    authored["entities"][4]["transform"]["translation"][1] = json!(0.45);
    let blocked_at_load = project(authored, false)?;
    let error = SceneRenderer::new(&blocked_at_load, 0)
        .err()
        .context("deep authored overlap should prevent initial spawn")?;
    assert_eq!(
        error.downcast_ref::<zeph_physics::PhysicsError>(),
        Some(&zeph_physics::PhysicsError::CharacterOverlap)
    );
    Ok(())
}

#[test]
fn rigid_body_3d_support_is_named_in_the_grounded_character_snapshot() -> Result<()> {
    let project = project(
        json!({"type":"entities","entities":[
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[4,0.2,4]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"crate","name":"Crate","transform":{"translation":[0,0.5,0],"scale":[1,0.5,1]},
             "components":[{"type":"zeph/rigid-body-3d","version":1},{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"player","name":"Player","transform":{"translation":[0,1.3,0]}}
        ],"character":{"actor":"player","colliders":[]}}),
        false,
    )?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    advance(&mut scene, 0..60)?;
    let character = scene.character_snapshot().unwrap();
    assert!(character.grounded);
    assert_eq!(character.ground, Some("crate"));
    Ok(())
}

#[test]
fn rigid_body_3d_fast_small_box_lands_on_a_thin_floor_and_another_lands_on_terrain() -> Result<()> {
    let project = project(
        json!({"type":"entities","terrain":crate::TerrainSettings::default(),"entities":[
            {"id":"floor","name":"Thin floor","transform":{"translation":[8,0,0],"scale":[1,0.01,1]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"tiny","name":"Tiny","transform":{"translation":[8,3,0],"scale":[0.025,0.025,0.025]},
             "components":[{"type":"zeph/rigid-body-3d","version":1,"fields":{"gravity_scale":8}},
                           {"type":"zeph/box-collider-3d","version":1}]},
            {"id":"terrain-box","name":"Terrain box","transform":{"translation":[0,2,0],"scale":[0.25,0.25,0.25]},
             "components":[{"type":"zeph/rigid-body-3d","version":1},{"type":"zeph/box-collider-3d","version":1}]}
        ]}),
        false,
    )?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    advance(&mut scene, 0..120)?;
    let tiny = scene.rigid_body_3d_snapshot("tiny").unwrap();
    let on_terrain = scene.rigid_body_3d_snapshot("terrain-box").unwrap();
    let terrain_y = project.scenes[0]
        .entities()
        .unwrap()
        .terrain
        .as_ref()
        .unwrap()
        .surface_height([0.0, 0.0])
        .unwrap();
    assert!((tiny.position[1] - 0.035).abs() < 0.012, "{tiny:?}");
    assert!(
        (on_terrain.position[1] - terrain_y - 0.25).abs() < 0.015,
        "{on_terrain:?}"
    );
    Ok(())
}

#[test]
fn rigid_body_3d_indexed_visual_child_rotates_without_changing_shared_static_geometry() -> Result<()>
{
    let project = project(
        json!({"type":"entities","entities":[
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[12,0.2,12]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"body","name":"Body","transform":{"translation":[0,3,0],"rotation_degrees":[0,0,31],"scale":[1,0.34,0.7]},
             "components":[{"type":"zeph/rigid-body-3d","version":1},{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"visual","name":"Visual","parent":"body","visual":{"type":"cube"},"transform":{"translation":[0.3,0,0]}},
            {"id":"match","name":"Static","visual":{"type":"cube"},
             "transform":{"translation":[5,1,0],"rotation_degrees":[0,0,31],"scale":[1,0.34,0.7]}}
        ]}),
        true,
    )?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    assert!(scene.uses_indexed_entities());
    let frame = |renderer: &mut SceneRenderer, elapsed| -> Result<_> {
        let frame = renderer.frame_at_current_pose(
            &project,
            Extent {
                width: 640,
                height: 480,
            },
            elapsed,
        )?;
        let visibility = frame.visibility.unwrap();
        visibility.validate()?;
        assert!(visibility.has_deforming_geometry());
        let vertices = visibility.mesh().unwrap().material_vertices().unwrap();
        assert_eq!(vertices.len(), 48);
        let mut samples = visibility
            .instances()
            .iter()
            .zip(vertices.as_chunks::<24>().0)
            .map(|(instance, vertices)| {
                let [x, y, z, half] = instance.center_half_size;
                let center = Vec3::new(x, y, z);
                let vertices = vertices
                    .iter()
                    .map(|vertex| {
                        let [nx, ny, nz, _] = vertex.normal_roughness;
                        let position = center + Vec3::from_array(vertex.position) * half;
                        (position, Vec3::new(nx, ny, nz))
                    })
                    .collect::<Vec<_>>();
                (center.x, vertices)
            })
            .collect::<Vec<_>>();
        samples.sort_by(|(left, _), (right, _)| left.total_cmp(right));
        Ok(samples
            .into_iter()
            .map(|(_, vertices)| vertices)
            .collect::<Vec<_>>())
    };
    let initial = frame(&mut scene, Duration::ZERO)?;
    let old_model = pose(&scene, "visual");
    advance(&mut scene, 0..120)?;
    let new_model = pose(&scene, "visual");
    let final_frame = frame(&mut scene, Duration::from_secs(u64::from(120 / FIXED_HZ)))?;
    let delta = new_model * old_model.inverse();
    let normal_matrix = Mat3::from_mat4(delta).inverse().transpose();
    assert!((initial[0][0].0 - final_frame[0][0].0).length() > 1.0);
    assert!(!normal_matrix.abs_diff_eq(Mat3::IDENTITY, 0.05));
    for ((start, start_normal), (end, end_normal)) in initial[0].iter().zip(&final_frame[0]) {
        assert!(
            end.abs_diff_eq(delta.transform_point3(*start), 3e-5),
            "{end} {start}"
        );
        assert!(end_normal.abs_diff_eq((normal_matrix * *start_normal).normalize(), 3e-5));
    }
    assert_eq!(initial[1], final_frame[1]);
    Ok(())
}
