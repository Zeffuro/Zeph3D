use std::{fs, path::Path, time::Duration};

use serde_json::{Value, json};
use zeph_rhi::{Extent, ResidentVisibilityInstances, VisibilityMesh};

use super::*;
use crate::SceneRenderer;

const SIZE: Extent = Extent {
    width: 640,
    height: 360,
};

fn project(root: &Path, script: &str, members: Value) -> Result<Project> {
    let scripts = root.join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("marker.luau"),
        format!(
            "--@property {{\"name\":\"marker\",\"type\":\"prefab\",\"default\":null}}\n{script}"
        ),
    )?;
    let manifest = json!({
        "version":1, "title":"Indexed markers", "default_scene":"stage",
        "prefabs":{"marker":{"version":1,"entities":members}},
        "scenes":[{"id":"stage","title":"Stage","background":[0,0,0],
            "source_mesh_coordinates":true,"hdr":{},
            "geometry":{"type":"entities","entities":[
                {"id":"driver","name":"Driver","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{
                        "source":"script/marker",
                        "script_property/script/marker/marker":{"type":"prefab","value":"marker"}
                    }}
                ]},
                {"id":"fixed","name":"Fixed","visual":{"type":"cube"},
                 "transform":{"translation":[200,0,0]}}
            ]}
        }]
    });
    fs::write(root.join("project.json"), manifest.to_string())?;
    Project::load(root)
}

fn frame(
    play: &mut SceneRenderer,
    project: &Project,
    millis: u64,
) -> Result<(VisibilityMesh, ResidentVisibilityInstances)> {
    let frame = play.frame_at_current_pose(project, SIZE, Duration::from_millis(millis))?;
    let visibility = frame.visibility.context("missing indexed submission")?;
    frame.lighting.context("missing lighting")?.validate()?;
    Ok((
        visibility.mesh().unwrap().clone(),
        visibility.resident_instances().unwrap().clone(),
    ))
}

fn pick(play: &SceneRenderer, point: [f32; 3]) -> Option<EntityId> {
    let frame = play.authored_pick_frame(SIZE)?;
    let pixels = frame.view().project(point)?;
    frame
        .closest_covered(pixels, |_, _| None)
        .map(|(entity, _)| entity)
}

#[test]
fn indexed_prefab_motion_and_replacement_keep_one_geometry_allocation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = project(
        root.path(),
        r#"
        local left, right
        local function spawn(x)
            return assert(world.spawn(script.marker, {x=x, y=0, z=0}))
        end
        return function(tick)
            if tick == 1 then
                left, right = spawn(-1), spawn(1)
            elseif tick == 2 then
                assert(left:set_translation({x=-1,y=0.5,z=0}))
                assert(left:child(1):set_rotation_degrees({x=0,y=45,z=0}))
            elseif tick == 3 then
                assert(world.despawn(right))
                right = spawn(1)
            elseif tick == 4 then
                assert(world.despawn(left))
                assert(world.despawn(right))
            end
            return {}
        end
    "#,
        json!([
            {"id":"arm","name":"Arm"},
            {"id":"mesh","name":"Marker","parent":"arm","visual":{"type":"cube"},
             "transform":{"scale":[-0.8,0.6,0.8]}}
        ]),
    )?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let (mesh, initial) = frame(&mut play, &project, 0)?;
    assert_eq!(initial.group_ends(), &[1, 1]);
    let (spawned_mesh, spawned) = frame(&mut play, &project, 17)?;
    assert!(spawned_mesh.same_allocation(&mesh));
    assert_eq!(spawned.group_ends(), &[1, 3]);
    let left = pick(&play, [-1.0, 0.0, 0.0]).context("left marker pick")?;
    let right = pick(&play, [1.0, 0.0, 0.0]).context("right marker pick")?;
    assert_ne!(left, right);

    let (moved_mesh, moved) = frame(&mut play, &project, 34)?;
    assert!(moved_mesh.same_allocation(&mesh));
    assert!(moved.shares_authored_slot_order(&spawned));
    assert!(moved.bases().iter().any(|&(slot, _)| slot >= 1));
    assert_eq!(pick(&play, [-1.0, 0.5, 0.0]), Some(left));
    assert_eq!(pick(&play, [1.0, 0.0, 0.0]), Some(right));

    let (replaced_mesh, replaced) = frame(&mut play, &project, 51)?;
    assert!(replaced_mesh.same_allocation(&mesh));
    assert!(replaced.same_active_slots(&moved));
    assert!(!replaced.shares_authored_slot_order(&moved));
    let replacement = pick(&play, [1.0, 0.0, 0.0]).context("replacement pick")?;
    assert_ne!(right, replacement);
    assert_eq!(pick(&play, [-1.0, 0.5, 0.0]), Some(left));

    let (reset_mesh, reset) = frame(&mut play, &project, 68)?;
    assert!(reset_mesh.same_allocation(&mesh));
    assert!(reset.same_allocation(&initial));
    assert!(pick(&play, [1.0, 0.0, 0.0]).is_none());
    assert!(play.entity_script_fault("driver").is_none());
    Ok(())
}

#[test]
fn indexed_prefab_rejects_unrepresentable_edits_before_the_first_extraction() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = project(
        root.path(),
        r#"
        local marker
        return function(tick)
            if tick == 1 then
                marker = assert(world.spawn(script.marker, {x=0,y=0,z=0}))
            elseif tick == 2 then
                assert(marker:set_translation({x=1,y=0,z=0}))
                local mesh = assert(assert(marker:child(1)):child(1))
                assert(mesh:set_rotation_degrees({x=0,y=0,z=90}))
            end
            return {}
        end
    "#,
        json!([
            {"id":"arm","name":"Arm",
             "transform":{"rotation_degrees":[0,0,45],"scale":[128.0,0.0078125,1.0]}},
            {"id":"mesh","name":"Marker","parent":"arm","visual":{"type":"cube"}}
        ]),
    )?;
    let mut play = SceneRenderer::new(&project, 0)?;
    play.advance_simulation(Duration::from_millis(34))?;
    assert!(
        play.entity_script_fault("driver")
            .is_some_and(|fault| fault.contains("cannot retain the indexed prefab basis")),
        "unexpected script result: {:?}",
        play.entity_script_fault("driver")
    );
    let (_, residents) = frame(&mut play, &project, 34)?;
    assert_eq!(residents.len(), 2);
    assert!(residents.bases().is_empty());
    assert_eq!(residents.instance(1).center_half_size[0], 0.0);
    Ok(())
}

#[test]
fn forced_indexed_character_scene_can_start_with_only_prefab_geometry() -> Result<()> {
    let root = tempfile::tempdir()?;
    project(
        root.path(),
        r#"
        return function(tick)
            if tick == 1 then
                assert(world.spawn(script.marker, {x=0,y=0,z=0}))
            end
            return {}
        end
        "#,
        json!([{"id":"marker","name":"Marker","visual":{"type":"cube"}}]),
    )?;
    let path = root.path().join("project.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let geometry = &mut manifest["scenes"][0]["geometry"];
    let entities = geometry["entities"].as_array_mut().unwrap();
    entities.pop();
    entities.extend([
        json!({"id":"actor","name":"Actor"}),
        json!({"id":"floor","name":"Floor",
               "transform":{"translation":[0,-0.75,0],"scale":[8,0.25,8]}}),
    ]);
    geometry["character"] = json!({"actor":"actor","colliders":[{"entity":"floor"}]});
    fs::write(&path, serde_json::to_vec(&manifest)?)?;
    let project = Project::load(root.path())?;
    let mut play = SceneRenderer::new(&project, 0)?;
    let (mesh, initial) = frame(&mut play, &project, 0)?;
    assert!(initial.is_empty());
    let (spawned_mesh, spawned) = frame(&mut play, &project, 17)?;
    assert_eq!(spawned.len(), 1);
    assert!(spawned_mesh.same_allocation(&mesh));
    assert!(play.entity_script_fault("driver").is_none());
    Ok(())
}
