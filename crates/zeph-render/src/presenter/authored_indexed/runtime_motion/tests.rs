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
