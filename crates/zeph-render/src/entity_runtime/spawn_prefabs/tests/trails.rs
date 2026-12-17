use super::*;

use crate::components::MovementTrail;

#[test]
fn script_prefab_trails_share_authored_capacity_and_release_retired_copies() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("spawn.luau"),
        r#"--!strict
--@property {"name":"target","type":"prefab","default":null}
local first
return function(tick)
    if tick == 1 then
        first = assert(world.spawn(script.target, {x=-1,y=0,z=0}))
        assert(world.spawn(script.target, {x=1,y=0,z=0}))
        local extra, reason = world.spawn(script.target, {x=0,y=0,z=0})
        assert(extra == nil and reason == "scene capacity exceeded by prefab spawn")
    elseif tick == 2 then
        assert(world.despawn(first))
    elseif tick == 3 then
        assert(world.spawn(script.target, {x=2,y=0,z=0}))
    end
    return {}
end
"#,
    )?;
    for indexed in [false, true] {
        let mut manifest = json!({
            "version":1,"title":"Spawned trail budget","default_scene":"room",
            "prefabs":{"target":{"version":1,"entities":[
                {"id":"marker","name":"Trail marker","transform":{"translation":[0,1,0]},
                 "components":[{"type":"zeph/movement-trail","version":1,
                                "fields":{"max_segments":16,"alpha":0.0}}]}
            ]}},
            "scenes":[{"id":"room","title":"Room","background":[0,0,0],
                "source_mesh_coordinates":indexed,"geometry":{"type":"entities","entities":[
                {"id":"placed","name":"Placed trail","visual":{"type":"cube"},
                 "components":[{"type":"zeph/movement-trail","version":1,
                                "fields":{"max_segments":32,"enabled":false}}]},
                {"id":"listener","name":"Listener","components":[
                    {"type":"zeph/luau-script","version":1,"fields":{"source":"script/spawn",
                     "script_property/script/spawn/target":{"type":"prefab","value":"target"}}}
                ]}
            ]}}]
        });
        if indexed {
            manifest["scenes"][0]["hdr"] = json!({});
        }
        fs::write(
            root.path().join("project.json"),
            serde_json::to_vec(&manifest)?,
        )?;
        let project = Project::load(root.path())?;
        let definition = &project.scenes[0];
        let scene = definition.entities().unwrap();
        assert_eq!(project.uses_authored_indexed(0, scene)?, indexed);
        let mut runtime = Runtime::default();
        let mut surfaces = MeshSurfaces::default();
        let mut skins = EntitySkins::new(false);
        let ids = spawn(
            &mut runtime,
            &project,
            scene,
            &Default::default(),
            &mut surfaces,
            (ViewStyle::Standard, indexed),
            &mut skins,
        )?;
        let listener = ids
            .iter()
            .find_map(|(&entity, id)| (id == "listener").then_some(entity))
            .unwrap();
        let instances = attach_runtime_components(
            &mut runtime,
            &project,
            scene,
            &ids,
            definition,
            (&mut surfaces, &mut skins),
            &mut Default::default(),
        )?;
        assert!(instances.uses_movement_trails);
        let markers = |runtime: &Runtime| {
            let mut rows = Vec::new();
            runtime.visit_spawned_hierarchy(|node| {
                if node.name == "Trail marker" {
                    let settings = runtime.component::<MovementTrail>(node.entity).unwrap();
                    assert_eq!(settings.max_segments, 16);
                    assert_eq!(settings.color[3], 0.0);
                    let (position, _) = runtime.fixed_rigid_transform(node.entity).unwrap();
                    rows.push((node.instance, node.entity, position));
                }
            });
            rows.sort_unstable_by_key(|row| row.0);
            rows
        };

        let tick = Duration::from_nanos(16_666_667);
        runtime.advance_current_pose(tick)?;
        let copies = markers(&runtime);
        assert_eq!(copies.len(), 2);
        assert_eq!(copies[0].2, Vec3::new(-1.0, 1.0, 0.0));
        assert_eq!(copies[1].2, Vec3::new(1.0, 1.0, 0.0));
        runtime.advance_current_pose(tick)?;
        assert_eq!(markers(&runtime), vec![copies[1]]);
        assert!(runtime.component::<MovementTrail>(copies[0].1).is_none());
        runtime.advance_current_pose(tick)?;
        let replacement = markers(&runtime);
        assert_eq!(replacement.len(), 2);
        assert_eq!(replacement[0], copies[1]);
        assert_ne!(replacement[1].1, copies[0].1);
        assert_eq!(replacement[1].2, Vec3::new(2.0, 1.0, 0.0));
        assert_eq!(runtime.luau_fault(listener), None);
    }
    Ok(())
}
