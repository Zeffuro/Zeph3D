use std::{fs, time::Duration};

use anyhow::Result;
use serde_json::json;
use zeph_rhi::Extent;

use crate::{
    AuthoredBatching, EntityTransform, Project, SceneRenderer,
    action_replay::{Recorder, Recording},
    editing::{EditCommand, EditSession},
};

#[test]
fn discovered_transform_writes_respect_physics_with_and_without_indexed_reservations() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let folder = root.path().join("assets/script");
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("probe.luau"),
        r#"--@property {"name":"reserved","type":"entity","default":null}
        return function(tick)
            if tick ~= 1 then return {} end
            local hit = assert(physics.raycast3d({x=0,y=0,z=4}, {x=0,y=0,z=-1}, 8))
            local body = assert(hit.entity)
            assert(not body:set_translation({x=1,y=0,z=0}))
            local child = assert(body:child(1))
            assert(child:set_rotation_degrees({x=0,y=0,z=30}))
            child.transform.translation = {x=1,y=0,z=0}
            child.transform.scale = {x=1.2,y=0.5,z=0.8}
            assert(child:translation().x == 1)
            return {}
        end"#,
    )?;
    let make_scene = |id, indexed: bool, reserved: bool| {
        let mut fields = json!({"source":"script/probe"});
        if reserved {
            fields["script_property/script/probe/reserved"] =
                json!({"type":"entity","value":"visual"});
        }
        let mut entities = vec![
            json!({"id":"probe","name":"Probe","components":[
                {"type":"zeph/luau-script","version":1,"fields":fields}]}),
            json!({"id":"body","name":"Collider","components":[
                {"type":"zeph/box-collider-3d","version":1}]}),
            json!({"id":"visual","name":"Visual","parent":"body","visual":{"type":"cube"}}),
        ];
        if indexed {
            entities.extend((0..128).map(|i| {
                json!({"id":format!("static-{i}"),"name":"Static","visual":{"type":"cube"},
                    "transform":{"translation":[200 + i,0,0]}})
            }));
        }
        json!({"id":id,"title":id,"background":[0,0,0],"geometry":{
            "type":"entities","entities":entities}})
    };
    let manifest = json!({
        "version":1,"title":"Discovered Transforms","default_scene":"streamed","scenes":[
            make_scene("streamed", false, false),
            make_scene("reserved", true, true),
            make_scene("shared", true, false)
        ]
    });
    fs::write(root.path().join("project.json"), manifest.to_string())?;
    let project = Project::load(root.path())?;
    for (index, batching) in [
        AuthoredBatching::BelowThreshold,
        AuthoredBatching::Indexed,
        AuthoredBatching::Indexed,
    ]
    .into_iter()
    .enumerate()
    {
        let mut scene = SceneRenderer::new(&project, index)?;
        assert_eq!(scene.authored_batching(), Some(batching));
        scene.advance_simulation(Duration::from_millis(17))?;
        assert_eq!(scene.entity_script_fault("probe"), None);
        let translation = |id| {
            scene
                .authored_translations()
                .find(|(name, _)| *name == id)
                .unwrap()
                .1
        };
        assert_eq!(translation("body"), [0.0; 3]);
        assert_eq!(translation("visual"), [1.0, 0.0, 0.0]);
    }
    Ok(())
}

#[test]
fn entity_luau_ray_queries_use_hierarchy_colliders_and_replay_fixed_ticks() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("assets/script");
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("probe.luau"),
        r#"
        local origin, direction = {x=0,y=0,z=4}, {x=0,y=0,z=-1}
        local selected
        return function(tick)
            local hit = assert(physics.raycast3d(origin, direction, 8))
            assert(hit.distance == 3 and hit.position.z == 1 and hit.normal.z == 1)
            assert(hit.entity:translation().x == -2)
            local sensor = assert(physics.raycast3d(origin, direction, 8, {include_sensors=true}))
            assert(sensor.entity:translation().z == 2 and sensor.distance < hit.distance)
            assert(not sensor.entity:set_outline_enabled(true))
            local miss, issue = physics.raycast3d(origin, direction, 8, {mask=0})
            assert(miss == nil and issue == nil)
            local invalid, bad = physics.raycast3d(origin, direction, -1)
            assert(invalid == nil and bad == "invalid 3D ray")
            if tick == 1 then
                selected = hit.entity
                assert(selected:set_outline_enabled(true))
                return {{1,1,0,0}}
            end
            assert(hit.entity == selected)
            assert(selected:set_outline_enabled(false))
            return {{1,2,0,0}}
        end"#,
    )?;
    let manifest = json!({
        "version":1,"title":"Scene rays","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"probe","name":"Probe","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{"source":"script/probe"}}]},
                {"id":"anchor","name":"Anchor","transform":{"translation":[2,0,0]}},
                {"id":"target","name":"Target","parent":"anchor","transform":{"translation":[-2,0,0]},
                 "visual":{"type":"cube"},"components":[
                    {"type":"zeph/box-collider-3d","version":1},
                    {"type":"zeph/outline","version":1,"fields":{"enabled":false,"red":0.875,"green":0.25,"blue":0.5}}]},
                {"id":"sensor","name":"Sensor","transform":{"translation":[0,0,2],"scale":[0.25,0.25,0.25]},
                 "components":[{"type":"zeph/box-trigger-3d","version":1}]}
            ]
        }}]
    });
    fs::write(root.path().join("project.json"), manifest.to_string())?;
    let project = Project::load(root.path())?;
    let outline = |scene: &mut SceneRenderer, elapsed| -> Result<_> {
        let extent = Extent {
            width: 640,
            height: 480,
        };
        Ok(scene
            .frame_at_current_pose(&project, extent, elapsed)?
            .vertices
            .iter()
            .any(|vertex| vertex.color == [0.875, 0.25, 0.5, 1.0]))
    };
    let probe_position = |scene: &SceneRenderer| -> [f32; 3] {
        scene
            .authored_translations()
            .find(|(name, _)| *name == "probe")
            .unwrap()
            .1
    };
    let mut scene = SceneRenderer::new(&project, 0)?;
    assert!(scene.supports_action_replay(&project));
    let first = Duration::from_millis(17);
    let second = Duration::from_millis(34);
    assert!(!outline(&mut scene, Duration::ZERO)?);
    assert!(
        outline(&mut scene, first)?,
        "{:?}",
        scene.entity_script_fault("probe")
    );
    assert_eq!(probe_position(&scene), [1., 0., 0.]);
    assert!(!outline(&mut scene, second)?);
    assert_eq!(probe_position(&scene), [2., 0., 0.]);
    assert_eq!(scene.entity_script_fault("probe"), None);

    let mut replayed = SceneRenderer::new(&project, 0)?;
    let recording = Recorder::new(&project, &replayed, 0, 2, None)?
        .finish()
        .encode()?;
    assert_eq!(
        Recording::parse(&recording)?.run_elapsed(&project, 0, &mut replayed, [640., 480.])?,
        2
    );
    assert_eq!(probe_position(&replayed), probe_position(&scene));
    assert!(!outline(&mut replayed, second)?);
    assert_eq!(replayed.entity_script_fault("probe"), None);
    Ok(())
}

#[test]
fn entity_luau_ray_queries_return_distinct_handles_for_linked_prefab_instances() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("assets/script");
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("prefab-probe.luau"),
        r#"
        local direction = {x=0,y=0,z=-1}
        return function()
            local left = assert(physics.raycast3d({x=-2,y=0,z=4}, direction, 8)).entity
            local right = assert(physics.raycast3d({x=2,y=0,z=4}, direction, 8)).entity
            assert(left and right and left ~= right)
            assert(left:set_outline_enabled(true))
            return {{1,1,0,0}}
        end"#,
    )?;
    let manifest = json!({
        "version":1,"title":"Prefab rays","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[
                {"id":"probe","name":"Probe","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{"source":"script/prefab-probe"}}]},
                {"id":"target","name":"Target","visual":{"type":"cube"},"components":[
                    {"type":"zeph/box-collider-3d","version":1},
                    {"type":"zeph/outline","version":1,"fields":{"enabled":false}}]}
            ]
        }}]
    });
    let path = root.path().join("project.json");
    fs::write(&path, manifest.to_string())?;
    let mut edit = EditSession::load(root.path())?;
    edit.execute(EditCommand::CapturePrefab {
        scene: "lab".into(),
        prefab: "stand".into(),
        entities: vec!["target".into()],
    })?;
    for (instance, x) in [("left", -2.), ("right", 2.)] {
        edit.execute(EditCommand::InstantiatePrefab {
            scene: "lab".into(),
            prefab: "stand".into(),
            instance: instance.into(),
            parent: None,
            transform: EntityTransform {
                translation: [x, 0., 0.],
                ..Default::default()
            },
        })?;
    }
    fs::write(&path, edit.manifest_json()?)?;
    let project = Project::load(root.path())?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    scene.advance_simulation(Duration::from_millis(17))?;
    assert_eq!(scene.entity_script_fault("probe"), None);
    assert!(
        scene
            .authored_translations()
            .any(|(id, pose)| id == "probe" && pose == [1., 0., 0.])
    );
    Ok(())
}
