use super::*;
use zeph_physics::{BodyDesc3d, BodyKind, PhysicsWorld3d};

fn manifest() -> Result<Value> {
    let mut value: Value = serde_json::from_slice(FOLLOW)?;
    value["collision_layers"] = json!([
        {"id":"world/ground","name":"Ground"},
        {"id":"world/ridge","name":"Ridge"}
    ]);
    let scene = &mut value["scenes"][0];
    let geometry = &mut scene["geometry"];
    geometry["entities"][1]
        .as_object_mut()
        .unwrap()
        .remove("parent");
    geometry["terrain"] = json!({
        "origin":[-1,0,2],"cell_size":1,"width":3,"depth":3,
        "heights":[0,0,0,0,2,0,0,0,0],
        "low_color":[0.1,0.2,0.3],"high_color":[0.4,0.5,0.6]
    });
    scene["cameras"]["motion"]["follow"] = json!({
        "type":"follow","follow":"subject","offset":[0,1,6],"position_damping":0,
        "collision":{"source":"solid_colliders"},"obstruction_mask":["world/ridge"]
    });
    Ok(value)
}

fn eye(value: &Value) -> Result<[f32; 3]> {
    let project = Project::read_manifest(serde_json::to_vec(value)?.as_slice())?;
    Ok(solid_sample(&project)?.eye())
}

#[test]
fn camera_follow_terrain_respects_masks_legacy_and_nearest_box() -> Result<()> {
    let plain = manifest()?;
    let blocked = eye(&plain)?;
    assert!((2.0..2.6).contains(&blocked[2]), "{blocked:?}");

    let mut with_character = plain.clone();
    with_character["scenes"][0]["geometry"]["character"] = json!({
        "actor":"focus","colliders":[],"collision":{"terrain":["world/ridge"],"camera":[]}
    });
    assert_eq!(eye(&with_character)?, blocked);
    for selection in [json!([]), json!(["world/ground"])] {
        let mut excluded = with_character.clone();
        excluded["scenes"][0]["geometry"]["character"]["collision"]["terrain"] = selection;
        assert_eq!(eye(&excluded)?, [0.0, 1.0, 6.0]);
    }
    for mask in [json!([]), json!(["world/ground"])] {
        let mut excluded = with_character.clone();
        excluded["scenes"][0]["cameras"]["motion"]["follow"]["obstruction_mask"] = mask;
        assert_eq!(eye(&excluded)?, [0.0, 1.0, 6.0]);
    }
    let mut old = with_character.clone();
    let follow = &mut old["scenes"][0]["cameras"]["motion"]["follow"];
    follow.as_object_mut().unwrap().remove("obstruction_mask");
    follow["collision"] = json!({});
    assert_eq!(eye(&old)?, [0.0, 1.0, 6.0]);
    old["scenes"][0]["cameras"]["motion"]["follow"]["collision"] = Value::Null;
    assert_eq!(eye(&old)?, [0.0, 1.0, 6.0]);

    let mut numeric = with_character;
    let character = &mut numeric["scenes"][0]["geometry"]["character"];
    character["collision"] = json!({});
    character["motor"] = json!({"collision_mask":1});
    assert_eq!(eye(&numeric)?, [0.0, 1.0, 6.0]);
    numeric["scenes"][0]["cameras"]["motion"]["follow"]["obstruction_mask"] =
        json!(["world/ground"]);
    assert_eq!(eye(&numeric)?, blocked);

    let mut with_wall = plain;
    with_wall["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id":"near-wall","name":"Near Wall",
            "transform":{"translation":[0,1,0.65],"scale":[1,1,0.1]},
            "components":[{"type":"zeph/box-collider-3d","version":1}]
        }));
    let nearest = eye(&with_wall)?;
    assert!((nearest[2] - 0.23).abs() < 0.002, "{nearest:?}");
    Ok(())
}

#[test]
fn camera_follow_terrain_checks_fixed_and_interpolated_motion_without_boxes() -> Result<()> {
    let mut value = manifest()?;
    value["scenes"][0]["geometry"]["entities"][1]["transform"]["translation"] = json!([-2, 0, 0]);
    let project = Project::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let scene = &project.scenes[0];
    let view = scene.cameras.find("follow").unwrap();
    let layers = project.collision_layers();
    let camera = |runtime: &zeph_scene::Runtime| {
        super::super::camera_tracking::sample(Some(runtime), scene, view, layers)
    };
    for velocity in [120.0, 240.0] {
        let mut parts = super::super::build(scene, &project, None, Some(&mut Default::default()))?;
        let runtime = parts.runtime.as_mut().unwrap();
        let authored = parts.authored.as_ref().unwrap();
        let subject = authored
            .entities()
            .find(|&(_, name)| name == "subject")
            .unwrap()
            .0;
        let mut world = PhysicsWorld3d::new(Vec3::ZERO, zeph_scene::physics::STEP_SECONDS)?;
        let body = world.insert_body(BodyDesc3d {
            kind: BodyKind::Kinematic,
            position: Vec3::new(-2.0, 0.0, 0.0),
            rotation: Quat::IDENTITY,
            linear_velocity: Vec3::X * velocity,
        })?;
        runtime.bind_physics_3d(world, vec![(subject, body)])?;
        attach_camera_tracking(scene, runtime, authored, None, layers)?;
        assert_eq!(camera(&*runtime)?.eye(), [-2.0, 1.0, 6.0]);
        runtime.advance(Duration::from_millis(25))?;
        if velocity == 240.0 {
            let target = runtime.extracted_rigid_transform(subject).unwrap().0;
            assert!(target.x.abs() < 0.001, "{target:?}");
            let interpolated = camera(&*runtime)?.eye();
            assert!((2.0..2.6).contains(&interpolated[2]), "{interpolated:?}");
        }
        runtime.advance_current_pose(Duration::ZERO)?;
        let fixed = camera(&*runtime)?.eye();
        if velocity == 120.0 {
            assert!((2.0..2.6).contains(&fixed[2]), "{fixed:?}");
        } else {
            assert_eq!(fixed[2], 6.0);
        }
    }
    Ok(())
}

#[test]
fn camera_follow_terrain_reuses_probe_until_terrain_changes() -> Result<()> {
    use std::sync::Arc;

    let value = manifest()?;
    let mut session = EditSession::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let saved = session.manifest_json()?;
    let scene = &session.project().scenes[0];
    let terrain = scene.entities().unwrap().terrain.as_ref().unwrap();
    let initial = solid_sample(session.project())?;
    let old_probe = scene.camera_terrain_probe.get(terrain)?;
    assert!(Arc::ptr_eq(
        &old_probe,
        &scene.camera_terrain_probe.get(terrain)?
    ));
    assert_eq!(session.manifest_json()?, saved);

    let mut flat = terrain.clone();
    flat.heights.fill(0.0);
    session.execute(EditCommand::SetTerrain {
        scene: "stage".into(),
        terrain: Some(flat.clone()),
    })?;
    assert_eq!(solid_sample(session.project())?.eye(), [0.0, 1.0, 6.0]);
    let new_probe = session.project().scenes[0]
        .camera_terrain_probe
        .get(&flat)?;
    assert!(!Arc::ptr_eq(&old_probe, &new_probe));
    session.execute(EditCommand::Undo {})?;
    assert_eq!(solid_sample(session.project())?, initial);
    Ok(())
}

fn ridge_manifest() -> Result<Value> {
    let mut value = manifest()?;
    let height: Vec<_> = (0..9)
        .flat_map(|row| [if row == 4 || row == 5 { 3.0 } else { 0.0 }; 9])
        .collect();
    let scene = &mut value["scenes"][0];
    scene["geometry"]["terrain"] = json!({
        "origin":[-4,0,-2],"cell_size":1,"width":9,"depth":9,"heights":height,
        "low_color":[0.1,0.2,0.3],"high_color":[0.4,0.5,0.6]
    });
    let follow = &mut scene["cameras"]["motion"]["follow"];
    follow["offset"] = json!([0, 2, 6]);
    follow["look_at"] = json!("subject");
    Ok(value)
}

#[test]
fn camera_follow_raise_frames_the_actor_and_falls_back_under_a_roof() -> Result<()> {
    let frames_actor = |value: &Value| -> Result<bool> {
        let project = Project::read_manifest(serde_json::to_vec(value)?.as_slice())?;
        let camera = solid_sample(&project)?;
        let clip = camera.view(SIZE, project.scenes[0].style).clip;
        Ok([-0.3, 0.3].into_iter().all(|x| {
            [0.0, 1.5].into_iter().all(|y| {
                [-0.3, 0.3].into_iter().all(|z| {
                    let corner = clip * Vec3::new(x, y, z).extend(1.0);
                    corner.w > 0.0 && corner.x.abs() < corner.w && corner.y.abs() < corner.w
                })
            })
        }))
    };
    let mut value = ridge_manifest()?;
    assert!(!frames_actor(&value)?);
    assert!(eye(&value)?[2] < 1.7);
    value["scenes"][0]["cameras"]["motion"]["follow"]["collision"]["obstruction"] =
        json!("raise_camera");
    assert!(frames_actor(&value)?);
    let raised = eye(&value)?;
    assert!(raised[1] > 4.0 && raised[2] > 2.5, "{raised:?}");

    let mut excluded = value.clone();
    excluded["scenes"][0]["geometry"]["character"] = json!({
        "actor":"focus","colliders":[],"collision":{"terrain":["world/ground"]}
    });
    assert_eq!(eye(&excluded)?, [0.0, 2.0, 6.0]);

    value["scenes"][0]["geometry"]["entities"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id":"roof","name":"Roof",
            "transform":{"translation":[0,2.25,2.8],"scale":[4,0.15,3.8]},
            "components":[{"type":"zeph/box-collider-3d","version":1}]
        }));
    let fallback = eye(&value)?;
    value["scenes"][0]["cameras"]["motion"]["follow"]["collision"]
        .as_object_mut()
        .unwrap()
        .remove("obstruction");
    assert_eq!(fallback, eye(&value)?);
    Ok(())
}

#[test]
fn camera_follow_raise_keeps_target_space_azimuth_and_an_independent_aim() -> Result<()> {
    let mut value = ridge_manifest()?;
    let scene = &mut value["scenes"][0];
    scene["geometry"]["entities"][1]["transform"]["rotation_degrees"] = json!([0, 20, 0]);
    let follow = &mut scene["cameras"]["motion"]["follow"];
    follow["look_at"] = json!("focus");
    follow["offset_space"] = json!("target");
    follow["collision"]["obstruction"] = json!("raise_camera");
    let project = Project::read_manifest(serde_json::to_vec(&value)?.as_slice())?;
    let raised = solid_sample(&project)?;
    let position = Vec3::from_array(raised.eye());
    let azimuth = Quat::from_rotation_y(20.0_f32.to_radians()) * Vec3::Z;
    assert!(position.y > 4.0, "{position:?}");
    assert!(position.with_y(0.0).normalize().abs_diff_eq(azimuth, 1e-5));
    assert!((raised.rotation() * Vec3::NEG_Z).abs_diff_eq((Vec3::Y - position).normalize(), 1e-5));
    Ok(())
}
