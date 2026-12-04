use std::{fs, path::Path};

use serde_json::{Value, json};
use zeph_rhi::{Extent, ResidentVisibilityInstances, VisibilityMesh};

use super::*;
use crate::{Project, SceneRenderer};

const SIZE: Extent = Extent {
    width: 640,
    height: 360,
};

fn project(root: &Path, script: Value) -> Result<Project> {
    let mut entities = vec![
        json!({"id":"driver","name":"Driver",
            "transform":{"rotation_degrees":[0,90,0],"scale":[1.25,1,1]},
            "components":[script]}),
        json!({"id":"child","name":"Child","parent":"driver","visual":{"type":"cube"},
            "transform":{"translation":[0,0.2,0],"scale":[0.4,0.4,0.4]},
            "components":[{"type":"zeph/visual-offset","version":1,"fields":{"x":0.2}}]}),
        json!({"id":"static","name":"Static","visual":{"type":"cube"},
            "transform":{"translation":[-3,0,0],"scale":[0.4,0.4,0.4]}}),
    ];
    for i in 0..120 {
        entities.push(json!({"id":format!("background-{i}"),"name":"Background",
            "visual":{"type":"cube"},"transform":{"translation":[200 + i,0,0]}}));
    }
    let manifest = json!({
        "version":1, "title":"Script batching", "default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0.02,0.02,0.02],
            "hdr":{"local_lights":[{"name":"Light","attached_to":"child",
                "position":[0,2,0],"color":[1,1,1],"intensity":4,"range":10,"casts_shadows":true}]},
            "geometry":{"type":"entities","entities":entities,"gameplay_values":{"ready":true}}}]
    });
    fs::write(root.join("project.json"), serde_json::to_vec(&manifest)?)?;
    Project::load(root)
}

fn slot(renderer: &SceneRenderer, name: &str) -> usize {
    let ids = renderer.authored_geometry.as_ref().unwrap();
    renderer
        .authored_indexed
        .as_ref()
        .unwrap()
        .picks
        .iter()
        .find(|pick| ids.name(pick.entity) == Some(name))
        .unwrap()
        .slot
}

struct Sample {
    mesh: VisibilityMesh,
    residents: ResidentVisibilityInstances,
    visible: Vec<u32>,
    local_faces: u32,
}

fn sample(renderer: &mut SceneRenderer, project: &Project, millis: u64) -> Result<Sample> {
    let frame = renderer.frame_at_current_pose(project, SIZE, Duration::from_millis(millis))?;
    let batch = frame.visibility.unwrap();
    let residents = batch.resident_instances().unwrap();
    let mut visible = Vec::new();
    batch.select_camera(&mut visible);
    let lighting = frame.lighting.unwrap();
    lighting.validate()?;
    Ok(Sample {
        mesh: batch.mesh().unwrap().clone(),
        residents: residents.clone(),
        visible,
        local_faces: lighting.local_shadow_face_count(),
    })
}

fn center(residents: &ResidentVisibilityInstances, slot: usize) -> Vec3 {
    Vec3::from_slice(&residents.as_slice()[slot].center_half_size)
}

#[test]
fn indexed_visual_yaw_uses_the_moving_actor_pose_and_pick_geometry() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let manifest = json!({
        "version":1,"title":"Visual Yaw","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],
            "source_mesh_coordinates":true,"hdr":{},
            "geometry":{"type":"entities","entities":[
                {"id":"actor","name":"Actor","transform":{"translation":[0,0.02,0]},
                 "visual":{"type":"mesh","asset":"mesh/waystation-relay"},
                 "components":[{"type":"zeph/visual-yaw","version":1,"fields":{"yaw":180}}]},
                {"id":"floor","name":"Floor","transform":{"translation":[0,-0.25,0],"scale":[8,0.25,8]}}
            ],"character":{"actor":"actor","facing":"movement","colliders":[{"entity":"floor"}]}}}]
    });
    let project = Project::read_with_assets(&root, &serde_json::to_vec(&manifest)?[..])?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let actor_slot = slot(&play, "actor");
    let actor = play.authored_indexed.as_ref().unwrap().picks[0].entity;
    assert_eq!(
        play.authored_geometry.as_ref().unwrap().name(actor),
        Some("actor")
    );
    let initial = sample(&mut play, &project, 0)?;
    let moving = serde_json::from_value(json!({
        "held":["move_right"],"pressed":[],"released":[],
        "strengths":[{"action":"move_right","magnitude":32768}]
    }))?;
    play.apply_input(&moving)?;
    play.advance_simulation(Duration::from_millis(34))?;
    let next = sample(&mut play, &project, 34)?;
    assert!(!next.mesh.same_allocation(&initial.mesh));

    let runtime = play.runtime.as_ref().unwrap();
    let (_, orientation) = runtime.fixed_rigid_transform(actor).unwrap();
    assert!((orientation * Vec3::NEG_Z).abs_diff_eq(Vec3::X, 1e-5));
    let model = runtime.fixed_visual_transform(actor).unwrap();
    assert!(
        model
            .transform_vector3(Vec3::Z)
            .normalize()
            .abs_diff_eq(Vec3::X, 1e-5)
    );
    let pick = play.authored_pick_frame(SIZE).unwrap();
    let cursor = pick
        .view()
        .project(center(&next.residents, actor_slot).to_array())
        .unwrap();
    assert_eq!(pick.pick(cursor), Some("actor"));
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn indexed_discovered_shared_basis_enrolls_and_survives_skipped_draws() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("motion.luau"),
        r#"return function(tick)
        local hit = assert(physics.raycast3d({x=0,y=0,z=4}, {x=0,y=0,z=-1}, 8))
        local collider = assert(hit.entity)
        assert(not collider:set_translation({x=0,y=2,z=0}))
        local mover = assert(collider:child(1))
        if tick == 1 then
            assert(mover:set_rotation_degrees({x=0,y=0,z=45}))
            assert(mover:set_scale({x=-2,y=1,z=1}))
        elseif tick == 3 then
            assert(mover:set_rotation_degrees({x=0,y=0,z=-45}))
        elseif tick == 5 then
            assert(mover:set_rotation_degrees({x=0,y=0,z=0}))
            assert(mover:set_scale({x=-1,y=1,z=1}))
        end
        return {}
    end"#,
    )?;
    let mut entities = vec![
        json!({"id":"probe","name":"Probe","components":[
            {"type":"zeph/luau-script","version":1,"fields":{"source":"script/motion"}}]}),
        json!({"id":"body","name":"Body","transform":{"scale":[1.25,1.0,1.0]},
            "components":[{"type":"zeph/box-collider-3d","version":1}]}),
        json!({"id":"mover","name":"Mover","parent":"body","visual":{"type":"cube"},
            "transform":{"translation":[-1,0,0],"scale":[-1,1,1]}}),
        json!({"id":"sibling","name":"Sibling","parent":"body","visual":{"type":"cube"},
            "transform":{"translation":[1,0,0],"scale":[-1,1,1]}}),
    ];
    entities.extend((0..120).map(|i| {
        json!({"id":format!("other-{i}"),"name":"Other",
        "visual":{"type":"cube"},"transform":{"translation":[200 + i,0,0]}})
    }));
    let manifest = json!({"version":1,"title":"Shared","default_scene":"lab","scenes":[
        {"id":"lab","title":"Lab","background":[0,0,0],"hdr":{},
         "geometry":{"type":"entities","entities":entities}}]});
    fs::write(root.path().join("project.json"), manifest.to_string())?;
    let project = Project::load(root.path())?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let mover = slot(&play, "mover");
    let sibling = slot(&play, "sibling");
    let id = play
        .authored_indexed
        .as_ref()
        .unwrap()
        .picks
        .iter()
        .find(|pick| pick.slot == mover)
        .unwrap()
        .entity;
    let initial = sample(&mut play, &project, 0)?;
    assert!(initial.residents.motion_partition().is_none());
    assert_eq!(
        initial.residents.group_for_slot(mover as u32),
        initial.residents.group_for_slot(sibling as u32)
    );

    play.advance_simulation(Duration::from_millis(17))?;
    play.advance_simulation(Duration::from_millis(34))?;
    let first = sample(&mut play, &project, 34)?;
    assert!(first.mesh.same_allocation(&initial.mesh));
    assert_eq!(
        first.residents.motion_partition().unwrap().moving_slots(),
        [mover]
    );
    assert!(first.residents.basis(mover).is_some());
    assert_eq!(
        first.residents.instance(sibling).center_half_size,
        initial.residents.instance(sibling).center_half_size
    );

    play.advance_simulation(Duration::from_millis(51))?;
    let second = sample(&mut play, &project, 51)?;
    assert_eq!(
        second.residents.instance(mover).center_half_size,
        first.residents.instance(mover).center_half_size
    );
    assert_ne!(second.residents.basis(mover), first.residents.basis(mover));
    assert!(second.residents.shares_static_poses(&first.residents));
    let toggle = |play: &mut SceneRenderer, visible| -> Result<()> {
        let runtime = play.runtime.as_mut().unwrap();
        runtime.set_subtree_visible(id, visible)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        Ok(())
    };
    toggle(&mut play, false)?;
    let hidden = sample(&mut play, &project, 51)?;
    assert!(!hidden.residents.slot_active(mover));
    assert!(hidden.residents.slot_active(sibling));
    toggle(&mut play, true)?;
    let revealed = sample(&mut play, &project, 51)?;
    assert!(revealed.residents.slot_active(mover));
    assert_eq!(
        revealed.residents.basis(mover),
        second.residents.basis(mover)
    );

    play.advance_simulation(Duration::from_millis(84))?;
    let restored = sample(&mut play, &project, 84)?;
    assert!(restored.residents.bases().is_empty());
    assert!(restored.mesh.same_allocation(&initial.mesh));
    assert!(restored.residents.same_packed_poses(&initial.residents));
    assert!(restored.residents.shares_static_poses(&second.residents));
    assert!(play.entity_script_fault("probe").is_none());
    let held = sample(&mut play, &project, 84)?;
    assert!(held.residents.same_allocation(&restored.residents));
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn indexed_discovered_shared_basis_rejects_an_unrepresentable_transaction() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("precision.luau"),
        r#"return function(tick)
        if tick == 1 then
            local hit = assert(physics.raycast3d({x=0,y=0,z=4}, {x=0,y=0,z=-1}, 8))
            local mover = assert(assert(assert(hit.entity):child(1)):child(1))
            assert(mover:set_translation({x=-0.25,y=0,z=0}))
            assert(mover:set_rotation_degrees({x=0,y=0,z=90}))
        end
        return {}
    end"#,
    )?;
    let mut entities = vec![
        json!({"id":"probe","name":"Probe","components":[
            {"type":"zeph/luau-script","version":1,"fields":{"source":"script/precision"}}]}),
        json!({"id":"body","name":"Body",
            "components":[{"type":"zeph/box-collider-3d","version":1}]}),
        json!({"id":"skew","name":"Skew","parent":"body",
            "transform":{"rotation_degrees":[0,0,45],"scale":[128.0,0.0078125,1.0]}}),
        json!({"id":"mover","name":"Mover","parent":"skew","visual":{"type":"cube"}}),
        json!({"id":"sibling","name":"Sibling","parent":"skew","visual":{"type":"cube"},
            "transform":{"translation":[1,0,0]}}),
    ];
    entities.extend((0..120).map(|i| {
        json!({"id":format!("other-{i}"),"name":"Other",
        "visual":{"type":"cube"},"transform":{"translation":[200 + i,0,0]}})
    }));
    let manifest = json!({"version":1,"title":"Shared","default_scene":"lab","scenes":[
        {"id":"lab","title":"Lab","background":[0,0,0],"hdr":{},
         "geometry":{"type":"entities","entities":entities}}]});
    fs::write(root.path().join("project.json"), manifest.to_string())?;
    let project = Project::load(root.path())?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let initial = sample(&mut play, &project, 0)?;
    play.advance_simulation(Duration::from_millis(17))?;
    assert!(
        matches!(play.entity_script_fault("probe"), Some(error)
        if error.contains("cannot retain the shared indexed basis")),
        "unexpected script result: {:?}",
        play.entity_script_fault("probe")
    );
    let rejected = sample(&mut play, &project, 17)?;
    assert!(rejected.mesh.same_allocation(&initial.mesh));
    assert!(rejected.residents.same_allocation(&initial.residents));
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn indexed_script_owner_basis_reserves_only_its_visual_branch() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("assets/script");
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("shape.luau"),
        r#"local transform = "zeph/transform"
        local rotation = property(transform, "rotation_" .. "degrees")
        local scale = property(transform, "scale")
        return function(tick)
            if tick == 1 then
                rotation:set({x=0, y=0, z=38})
                scale:set({x=1.35, y=0.44, z=0.64})
            elseif tick == 3 then
                rotation:set({x=0, y=90, z=0})
                scale:set({x=1.25, y=1, z=1})
            end
            return {}
        end"#,
    )?;
    let project = project(
        root.path(),
        json!({"type":"zeph/luau-script","version":1,"fields":{"source":"script/shape"}}),
    )?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let child = slot(&play, "child");
    let fixed = slot(&play, "static");
    let batch = play.authored_indexed.as_ref().unwrap();
    assert_eq!(batch.rigid_bodies.len(), 1);
    assert!(
        batch
            .picks
            .iter()
            .find(|pick| pick.slot == child)
            .unwrap()
            .rigid_body
            .is_some()
    );
    let initial = sample(&mut play, &project, 0)?;
    play.advance_simulation(Duration::from_millis(17))?;
    let moved = sample(&mut play, &project, 17)?;
    assert!(!moved.mesh.same_allocation(&initial.mesh));
    assert!(moved.residents.shares_static_poses(&initial.residents));
    assert!(moved.residents.same_motion_slots(&initial.residents));
    assert_ne!(
        moved.residents.as_slice()[child].center_half_size,
        initial.residents.as_slice()[child].center_half_size
    );
    assert_eq!(
        moved.residents.as_slice()[fixed].center_half_size,
        initial.residents.as_slice()[fixed].center_half_size
    );
    let held = sample(&mut play, &project, 34)?;
    assert!(held.mesh.same_allocation(&moved.mesh));
    assert!(held.residents.same_allocation(&moved.residents));
    play.advance_simulation(Duration::from_millis(51))?;
    let restored = sample(&mut play, &project, 51)?;
    assert!(restored.mesh.shares_material_vertex_span(
        &initial.mesh,
        0..initial.mesh.material_vertex_count().unwrap(),
    ));
    let unchanged = restored
        .mesh
        .authored_vertex_copies(&moved.mesh)
        .expect("copy plan from currently uploaded geometry");
    assert_eq!(unchanged.len(), 1);
    assert_eq!(
        unchanged[0].source.len() + 24,
        moved.mesh.material_vertex_count().unwrap()
    );
    assert_eq!(unchanged[0].source.start, unchanged[0].destination);
    assert_eq!(
        restored.residents.instance(child).center_half_size,
        initial.residents.instance(child).center_half_size,
    );
    assert!(play.entity_script_fault("driver").is_none());
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn indexed_script_subtree_keeps_slots_when_translated_hidden_and_restored() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("assets/script");
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("toggle.luau"),
        r#"return function(tick)
            if tick == 1 then return {{1,3,0,0}}, {visible = false} end
            if tick == 2 then return {{1,1,0,0}}, {visible = true} end
            return {}
        end"#,
    )?;
    let project = project(
        root.path(),
        json!({"type":"zeph/luau-script","version":1,
        "fields":{"source":"script/toggle"}}),
    )?;
    let mut play = SceneRenderer::new(&project, 0)?;
    assert!(
        play.authored_indexed
            .as_ref()
            .unwrap()
            .rigid_bodies
            .is_empty()
    );
    let child = slot(&play, "child");
    let fixed = slot(&play, "static");
    let initial = sample(&mut play, &project, 0)?;
    assert!(initial.visible.contains(&(child as u32)));
    let start = center(&initial.residents, child);
    let cursor = play
        .authored_pick_frame(SIZE)
        .unwrap()
        .view()
        .project(start.to_array())
        .unwrap();
    assert_eq!(
        play.authored_pick_frame(SIZE).unwrap().pick(cursor),
        Some("child")
    );
    let hidden = sample(&mut play, &project, 17)?;
    assert!(hidden.mesh.same_allocation(&initial.mesh));
    assert!(hidden.residents.shares_static_poses(&initial.residents));
    assert!(hidden.residents.same_motion_slots(&initial.residents));
    assert!(!hidden.residents.slot_active(child));
    assert!(hidden.residents.slot_active(fixed));
    assert!(!hidden.visible.contains(&(child as u32)));
    assert!(hidden.visible.contains(&(fixed as u32)));
    assert_eq!(hidden.local_faces, 0);
    assert!(
        !play
            .authored_pick_frame(SIZE)
            .unwrap()
            .overlapping(cursor)
            .contains(&"child")
    );
    let restored = sample(&mut play, &project, 34)?;
    assert!(restored.mesh.same_allocation(&initial.mesh));
    assert!(restored.residents.shares_static_poses(&initial.residents));
    assert!(restored.residents.same_active_slots(&initial.residents));
    assert!(restored.visible.contains(&(child as u32)));
    assert_eq!(restored.local_faces, initial.local_faces);
    assert_eq!(restored.local_faces, 6);
    let position = center(&restored.residents, child);
    assert!(position.abs_diff_eq(start + Vec3::X, 1e-6));
    let pick = play.authored_pick_frame(SIZE).unwrap();
    assert_eq!(
        pick.pick(pick.view().project(position.to_array()).unwrap()),
        Some("child")
    );
    let held = sample(&mut play, &project, 34)?;
    assert!(held.residents.same_allocation(&restored.residents));
    assert!(play.entity_script_fault("driver").is_none());
    let authored = sample(&mut SceneRenderer::authored(&project, 0)?, &project, 34)?;
    assert!(!authored.residents.has_motion_slots());
    assert_eq!(center(&authored.residents, child), start);
    Ok(())
}

#[cfg(feature = "wasm")]
#[test]
fn indexed_rust_script_moves_child_without_changing_static_slots() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("assets/plugin");
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("shuttle.wasm"),
        include_bytes!("../../../../../../projects/showcase/assets/plugin/shuttle.wasm"),
    )?;
    let project = project(
        root.path(),
        json!({"type":"zeph/wasm-script","version":1,
        "fields":{"source":"plugin/shuttle"}}),
    )?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let initial = sample(&mut play, &project, 0)?;
    let moved = sample(&mut play, &project, 17)?;
    assert!(moved.mesh.same_allocation(&initial.mesh));
    assert!(moved.residents.same_active_slots(&initial.residents));
    assert!(moved.residents.shares_static_poses(&initial.residents));
    let child = slot(&play, "child");
    let fixed = slot(&play, "static");
    assert!(initial.visible.contains(&(child as u32)));
    assert_eq!(moved.local_faces, initial.local_faces);
    assert!(center(&moved.residents, child).abs_diff_eq(
        center(&initial.residents, child) + Vec3::new(-1.8125, 0.375, -0.875),
        1e-6
    ));
    assert_eq!(
        center(&moved.residents, fixed),
        center(&initial.residents, fixed)
    );
    assert!(play.entity_wasm_fault("driver").is_none());
    Ok(())
}
