use std::{fs, time::Duration};

use anyhow::{Context, Result};
use serde_json::json;
use zeph_rhi::{Extent, MAX_VERTICES};

use crate::{Project, SceneRenderer, geometry::CUBE_VERTICES};

const SIZE: Extent = Extent {
    width: 640,
    height: 480,
};

#[test]
fn script_prefab_outline_is_live_on_first_callback_and_retires_hover() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("spawn.luau"),
        r#"--!strict
--@property {"name":"pickup","type":"prefab","default":null}
local first, left, right
return function(tick)
    if tick == 1 then
        first = assert(world.spawn(script.pickup, {x=-1.25,y=0,z=0}))
        right = assert(world.spawn(script.pickup, {x=1.25,y=0,z=0}))
        assert(first:child(1) == nil)
    elseif tick == 2 then
        left, right = assert(first:child(1)), assert(right:child(1))
        local empty = assert(first:child(2))
        assert(empty.outline == nil and not empty:set_outline_enabled(true))
        assert(not left.outline.enabled and not right.outline.enabled)
    elseif tick == 3 then
        assert(left.outline.enabled and right.outline.enabled)
        assert(left.outline.width == 6 and right.outline.width == 6)
        left.outline.red = 0.625
        left.outline.on_hover = true
        right.outline.blue = 0.25
        assert(right.outline.red == 0.875 and not right.outline.on_hover)
    elseif tick == 4 then
        assert(left.outline.red == 0.625 and left.outline.on_hover)
        left.outline.blue = 0.125
        assert(world.despawn(first))
        first = assert(world.spawn(script.pickup, {x=-1.25,y=0,z=0}))
    elseif tick == 5 then
        local replacement = assert(first:child(1))
        assert(left.outline == nil and not left:set_outline_enabled(true))
        assert(replacement ~= left and not replacement.outline.enabled)
        assert(right.outline.blue == 0.25 and right.outline.enabled)
    end
    return {}
end
"#,
    )?;
    fs::write(
        scripts.join("badge.luau"),
        r#"--!strict
local started = false
return function(_, _, _, _, gameplay)
    if not started then
        started = true
        local style = assert(gameplay.outline)
        assert(not style.enabled and style.width == 3)
        return {}, {outline={enabled=true, width=6, color={r=.875,g=.25,b=.5}}}
    end
    return {}
end
"#,
    )?;
    fs::write(
        root.path().join("project.json"),
        br#"{
          "version":1,"title":"Prefab contours","default_scene":"room",
          "prefabs":{"pickup":{"version":1,"entities":[
            {"id":"badge","name":"Badge","visual":{"type":"cube"},
             "transform":{"scale":[0.4,0.4,0.4]},"components":[
              {"type":"zeph/outline","version":1,"fields":{"enabled":false}},
              {"type":"zeph/luau-script","version":1,"fields":{"source":"script/badge"}}]},
            {"id":"empty","name":"Empty","components":[
              {"type":"zeph/outline","version":1,"fields":{"enabled":true,"on_hover":true}}]}
          ]}},
          "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"listener","name":"Listener","components":[
              {"type":"zeph/luau-script","version":1,"fields":{"source":"script/spawn",
                "script_property/script/spawn/pickup":{"type":"prefab","value":"pickup"}}}
            ]}]}}]}
        "#,
    )?;
    let project = Project::load(root.path())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let left = [0.625, 0.25, 0.5, 1.0];
    let right = [0.875, 0.25, 0.25, 1.0];
    let fresh = [0.875, 0.25, 0.5, 1.0];
    let drawn = |scene: &mut SceneRenderer, millis| -> Result<[bool; 3]> {
        let frame = scene.frame_at_current_pose(&project, SIZE, Duration::from_millis(millis))?;
        Ok([left, right, fresh].map(|color| frame.vertices.iter().any(|v| v.color == color)))
    };
    assert_eq!(drawn(&mut scene, 0)?, [false; 3]);
    assert_eq!(drawn(&mut scene, 17)?, [false; 3]);
    assert!(!scene.uses_visual_pointer());
    assert_eq!(drawn(&mut scene, 51)?, [false, true, false]);
    assert!(scene.uses_pointer_outlines());
    let pointer = scene
        .authored_pick_frame(SIZE)
        .and_then(|frame| frame.view().project([-1.25, 0.0, 0.0]))
        .context("spawned badge projects into the frame")?;
    assert!(scene.update_pointer_outline(SIZE, Some(pointer)));
    assert_eq!(drawn(&mut scene, 51)?, [true, true, false]);
    assert_eq!(drawn(&mut scene, 68)?, [false, true, false]);
    assert!(!scene.uses_pointer_outlines());
    assert_eq!(drawn(&mut scene, 85)?, [false, true, true]);
    let faults: Vec<_> = scene.entity_script_faults().collect();
    assert!(faults.is_empty(), "{faults:?}");

    for (millis, expected) in [(51, [false, true, false]), (85, [false, true, true])] {
        let mut catch_up = SceneRenderer::new(&project, 0)?;
        assert_eq!(drawn(&mut catch_up, millis)?, expected);
        assert_eq!(catch_up.uses_pointer_outlines(), millis == 51);
        let faults: Vec<_> = catch_up.entity_script_faults().collect();
        assert!(faults.is_empty(), "{faults:?}");
    }
    Ok(())
}

#[test]
fn script_prefab_outlines_yield_stream_space_to_base_geometry() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("spawn.luau"),
        r#"--!strict
--@property {"name":"full","type":"prefab","default":null}
--@property {"name":"probe","type":"prefab","default":null}
local full
return function(tick)
    if tick == 1 then
        full = assert(world.spawn(script.full, {x=0,y=0,z=0}))
        local probe, reason = world.spawn(script.probe, {x=0,y=0,z=0})
        assert(probe == nil and reason == "scene capacity exceeded by prefab spawn")
    elseif tick == 2 then
        assert(world.despawn(full))
    elseif tick == 3 then
        assert(world.spawn(script.probe, {x=0,y=0,z=0}))
    end
    return {}
end
"#,
    )?;
    let count = MAX_VERTICES / CUBE_VERTICES;
    let cubes: Vec<_> = (0..count)
        .map(|index| {
            json!({
                "id":format!("cube-{index}"),"name":"Cube","visual":{"type":"cube"},"components":[
                    {"type":"zeph/outline","version":1,"fields":{"red":0.875,"green":0.25,"blue":0.5}}
                ]
            })
        })
        .collect();
    fs::write(
        root.path().join("project.json"),
        serde_json::to_vec(&json!({
            "version":1,"title":"Prefab contour capacity","default_scene":"room",
            "prefabs":{
                "full":{"version":1,"entities":cubes},
                "probe":{"version":1,"entities":[cubes[0].clone()]}
            },
            "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{
                "type":"entities","entities":[{"id":"listener","name":"Listener","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{"source":"script/spawn",
                        "script_property/script/spawn/full":{"type":"prefab","value":"full"},
                        "script_property/script/spawn/probe":{"type":"prefab","value":"probe"}}}
                ]}]}}]
        }))?,
    )?;
    let project = Project::load(root.path())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let vertices = |scene: &mut SceneRenderer, millis| -> Result<_> {
        let frame = scene.frame_at_current_pose(&project, SIZE, Duration::from_millis(millis))?;
        Ok((
            frame.vertices.len(),
            frame
                .vertices
                .iter()
                .filter(|v| v.color == [0.875, 0.25, 0.5, 1.0])
                .count(),
        ))
    };
    let (baseline, outlines) = vertices(&mut scene, 0)?;
    assert_eq!(outlines, 0);
    let (full, outlines) = vertices(&mut scene, 17)?;
    assert_eq!(full - outlines, baseline + count * CUBE_VERTICES);
    assert!(full <= MAX_VERTICES);
    assert_eq!(vertices(&mut scene, 34)?, (baseline, 0));
    let (with_probe, outlines) = vertices(&mut scene, 51)?;
    assert_eq!(with_probe - outlines, baseline + CUBE_VERTICES);
    assert!(outlines > 0);
    assert_eq!(scene.entity_script_fault("listener"), None);
    Ok(())
}
