use std::{fs, time::Duration};

use anyhow::Result;
use glam::{Vec2, Vec3};
use serde_json::json;
use zeph_input::PlayerActions;
use zeph_rhi::Extent;
use zeph_scene::{PointerArea, Runtime};

use crate::{Project, SceneRenderer, ViewStyle, action_replay::advance_replay_tick};

use super::super::{
    EntitySkins, MeshSurfaces, attach_runtime_components, prefab_physics::PrefabPhysics, spawn,
};
use super::{PhysicsRecipe, ResolvedPrefabLibrary};

mod outlines;
mod trails;

#[test]
fn spawned_luau_faults_track_assets_across_retirement() -> Result<()> {
    check_fault_sources(
        "zeph/luau-script",
        "script",
        "luau",
        b"return function() return {{2,1,2,3}} end",
    )
}

#[cfg(feature = "wasm")]
#[test]
fn spawned_wasm_faults_track_assets_across_retirement() -> Result<()> {
    check_fault_sources(
        "zeph/wasm-script",
        "plugin",
        "wasm",
        include_bytes!("../wasm_tests/ray_guest.wasm"),
    )
}

#[cfg(feature = "wasm")]
#[test]
fn wasm_candidate_reaches_shared_and_prefab_only_scripts() -> Result<()> {
    let (_root, project) = fault_sources_project(
        "zeph/wasm-script",
        "plugin",
        "wasm",
        include_bytes!("../wasm_tests/ray_guest.wasm"),
    )?;
    let fixed = include_bytes!("../../../../../projects/showcase/assets/plugin/shuttle.wasm");
    let faults = |mut scene: SceneRenderer| -> Result<_> {
        scene.advance_simulation(Duration::from_millis(34))?;
        assert_eq!(scene.entity_script_fault("spawner"), None);
        let mut instances = std::collections::BTreeSet::new();
        scene.visit_spawned_hierarchy(|node| {
            instances.insert(node.instance);
        });
        assert_eq!(instances.into_iter().collect::<Vec<_>>(), [1, 2]);
        let mut failures: Vec<_> = scene
            .entity_wasm_fault_details()
            .map(|(name, _, asset)| (name.to_owned(), asset.unwrap().to_owned()))
            .collect();
        failures.sort_unstable();
        Ok(failures)
    };
    let original = SceneRenderer::new(&project, 0)?;
    let candidate = |asset| {
        SceneRenderer::with_wasm_candidate(&project, 0, &zeph_asset::AssetId::parse(asset)?, fixed)
    };
    let placed = ("placed".to_owned(), "plugin/first".to_owned());
    let left = ("Twin (spawn 1)".to_owned(), "plugin/first".to_owned());
    let right = ("Twin (spawn 2)".to_owned(), "plugin/second".to_owned());
    assert_eq!(
        faults(candidate("plugin/first")?)?,
        std::slice::from_ref(&right)
    );
    assert_eq!(
        faults(candidate("plugin/second")?)?,
        [left.clone(), placed.clone()]
    );
    let all = [left, right, placed];
    assert_eq!(faults(original)?, all);
    assert_eq!(faults(SceneRenderer::new(&project, 0)?)?, all);
    Ok(())
}

fn fault_sources_project(
    component: &str,
    directory: &str,
    extension: &str,
    guest: &[u8],
) -> Result<(tempfile::TempDir, Project)> {
    let root = tempfile::tempdir()?;
    let assets = root.path().join("assets");
    fs::create_dir_all(assets.join("script"))?;
    fs::create_dir_all(assets.join(directory))?;
    for name in ["first", "second"] {
        fs::write(
            assets.join(directory).join(format!("{name}.{extension}")),
            guest,
        )?;
    }
    fs::write(
        assets.join("script/spawn.luau"),
        r#"--!strict
--@property {"name":"left","type":"prefab","default":null}
--@property {"name":"right","type":"prefab","default":null}
local first, early
return function(tick)
    if tick == 1 then
        first = assert(world.spawn(script.left, {x=-1,y=0,z=0}))
        assert(world.spawn(script.right, {x=1,y=0,z=0}))
    elseif tick == 3 then
        assert(world.despawn(first))
        assert(world.spawn(script.right, {x=-1,y=0,z=0}))
    elseif tick == 4 then
        early = assert(world.spawn(script.left, {x=2,y=0,z=0}))
    elseif tick == 5 then
        assert(world.despawn(early))
    end
    return {}
end
"#,
    )?;
    let first = format!("{directory}/first");
    let second = format!("{directory}/second");
    let member = |source: &str| {
        json!({
            "id":"placed","name":"Twin","components":[{"type":component,"version":1,"fields":{"source":source}}]
        })
    };
    let manifest = json!({
        "version":1,"title":"Fault sources","default_scene":"lab",
        "prefabs":{
            "left":{"version":1,"entities":[member(&first)]},
            "right":{"version":1,"entities":[member(&second)]}
        },
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[member(&first),
                {"id":"spawner","name":"Spawner","components":[{"type":"zeph/luau-script","version":1,"fields":{
                    "source":"script/spawn",
                    "script_property/script/spawn/left":{"type":"prefab","value":"left"},
                    "script_property/script/spawn/right":{"type":"prefab","value":"right"}
                }}]}
            ]
        }}]
    });
    fs::write(root.path().join("project.json"), manifest.to_string())?;
    let project = Project::load(root.path())?;
    Ok((root, project))
}

fn check_fault_sources(
    component: &str,
    directory: &str,
    extension: &str,
    guest: &[u8],
) -> Result<()> {
    let (_root, project) = fault_sources_project(component, directory, extension, guest)?;
    let first = format!("{directory}/first");
    let second = format!("{directory}/second");
    let mut scene = SceneRenderer::new(&project, 0)?;
    let mut check = |millis, expected: &[(&str, &str)], retired: &[(&str, &str)]| -> Result<()> {
        scene.advance_simulation(Duration::from_millis(millis))?;
        assert_eq!(scene.entity_script_fault("spawner"), None);
        let mut actual: Vec<_> = scene
            .entity_script_fault_details()
            .chain(scene.entity_wasm_fault_details())
            .map(|(name, message, source)| {
                assert!(!message.is_empty());
                (name, source.unwrap())
            })
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected);
        let removed: Vec<_> = scene
            .retired_entity_script_fault_details()
            .chain(scene.retired_entity_wasm_fault_details())
            .map(|(name, message, source)| {
                assert!(!message.is_empty());
                (name, source.unwrap())
            })
            .collect();
        assert_eq!(removed, retired);
        assert_eq!(
            scene.retired_entity_wasm_fault_details().count(),
            if extension == "wasm" {
                retired.len()
            } else {
                0
            }
        );
        Ok(())
    };
    let placed = ("placed", first.as_str());
    let left = ("Twin (spawn 1)", first.as_str());
    let right = ("Twin (spawn 2)", second.as_str());
    let replacement = ("Twin (spawn 3)", second.as_str());
    let early = ("Twin (spawn 4)", first.as_str());
    check(17, &[placed], &[])?;
    check(34, &[left, right, placed], &[])?;
    check(51, &[right, placed], &[left])?;
    let survivors = [right, replacement, placed];
    check(68, &survivors, &[])?;
    check(101, &survivors, &[early])?;
    check(101, &survivors, &[early])?;
    check(117, &survivors, &[])
}

#[test]
fn script_prefab_bone_trigger_prepares_layers_and_connections_for_the_destination() -> Result<()> {
    let manifest = json!({
        "version":1,"title":"Spawned sensor recipe","default_scene":"room",
        "collision_layers":[{"id":"layer/probe","name":"Probe"}],
        "prefabs":{
            "outer":{"version":1,"entities":[{"id":"mount","name":"Mount"}],
                "instances":[{"anchor":"mount","prefab":"sweep"}]},
            "sweep":{"version":1,"entities":[
                {"id":"rig","name":"Rig","visual":{"type":"skinned","asset":"anim/test"}},
                {"id":"sensor","name":"Sensor","parent":"rig","components":[
                    {"type":"zeph/bone-trigger-3d","version":1,"fields":{
                        "joint":"Joint","membership":["layer/probe"],"connections":[
                            {"event":"entered","variable":"hits",
                                "action":{"type":"add_integer","amount":1},"once":true}
                        ]
                    }}
                ]}
            ]}
        },
        "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{
            "type":"entities","entities":[],"gameplay_values":{"hits":0}
        }}]
    });
    let prepare = |manifest: &serde_json::Value| -> Result<_> {
        let project = Project::read_manifest(manifest.to_string().as_bytes())?;
        let definition = &project.scenes[0];
        let branch = ResolvedPrefabLibrary::new(project.prefabs())?.instantiate(
            "outer",
            serde_json::from_value(json!({"id":"spawn-root","name":"Sweep"}))?,
        )?;
        let recipe = PhysicsRecipe::prepare(
            &branch,
            definition,
            project.collision_layers(),
            &project.gameplay_variables_for(definition.entities()),
        )?;
        let mut physics = PrefabPhysics::default();
        if let Some(recipe) = recipe {
            physics.register(&recipe);
        }
        Ok((physics.has_spatial, physics.has_bone_triggers))
    };
    assert_eq!(prepare(&manifest)?, (true, true));

    let mut invalid = manifest.clone();
    invalid["collision_layers"] = json!([]);
    let error = format!("{:#}", prepare(&invalid).unwrap_err());
    assert!(error.contains("membership for Bone Trigger 3D \"Sensor\""));
    assert!(error.contains("unknown collision layer layer/probe"));

    let mut invalid = manifest.clone();
    invalid["scenes"][0]["geometry"]["gameplay_values"] = json!({});
    let error = format!("{:#}", prepare(&invalid).unwrap_err());
    assert!(error.contains("connections for Bone Trigger 3D \"Sensor\""));
    assert!(error.contains("unknown gameplay variable \"hits\""));

    let mut unset = manifest;
    unset["prefabs"]["sweep"]["entities"][1]["components"][0]["fields"]["joint"] =
        serde_json::Value::Null;
    assert_eq!(prepare(&unset)?, (false, false));
    Ok(())
}

#[test]
fn pointer_areas_follow_authored_and_script_spawned_hierarchies() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("spawn.luau"),
        r#"--!strict
--@property {"name":"target","type":"prefab","default":null}
local instance, member
return function(tick, _, _, _, gameplay)
    if tick == 1 then
        instance = assert(world.spawn(script.target, {x=9,y=0,z=0}))
    elseif tick == 2 then
        local rows = gameplay.visual_pointer_events
        assert(#rows == 1 and rows[1].phase == "entered")
        member = assert(rows[1].entity)
        assert(world.despawn(instance))
        instance = assert(world.spawn(script.target, {x=-4,y=0,z=0}))
    elseif tick == 3 then
        local rows = gameplay.visual_pointer_events
        assert(#rows == 2 and rows[1].phase == "exited" and rows[2].phase == "entered")
        assert(rows[1].entity == nil and member:translation() == nil)
        assert(rows[2].entity ~= nil and rows[2].entity ~= member)
    end
    return {}
end
"#,
    )?;
    fs::write(root.path().join("project.json"), br#"{
      "version":1,"title":"Pointer Areas","default_scene":"room",
      "prefabs":{"target":{"version":1,"entities":[
        {"id":"frame","name":"Frame","transform":{"rotation_degrees":[0,0,90],"scale":[2,3,1]}},
        {"id":"area","name":"Area","parent":"frame","transform":{"translation":[1,0,0]},
         "components":[{"type":"zeph/pointer-area","version":1,"fields":{"width":4,"height":2,"depth":6}}]}
      ]}},
      "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{"type":"entities","entities":[
        {"id":"parent","name":"Parent","transform":{"translation":[1,2,0]}},
        {"id":"area","name":"Area","parent":"parent","transform":{"translation":[1,3,0]},
         "components":[{"type":"zeph/pointer-area","version":1,"fields":{"width":2,"height":4,"planar":true}}]},
        {"id":"listener","name":"Listener","components":[{"type":"zeph/luau-script","version":1,"fields":{
         "source":"script/spawn","script_property/script/spawn/target":{"type":"prefab","value":"target"}}}]}
      ]}}]}
"#)?;
    let project = Project::load(root.path())?;
    let definition = &project.scenes[0];
    let scene = definition.entities().unwrap();
    let mut runtime = Runtime::default();
    let mut surfaces = MeshSurfaces::default();
    let mut skins = EntitySkins::new(false);
    let ids = spawn(
        &mut runtime,
        &project,
        scene,
        &Default::default(),
        &mut surfaces,
        (ViewStyle::Standard, false),
        &mut skins,
    )?;
    let id = |name: &str| {
        ids.iter()
            .find_map(|(&id, key)| (name == key.as_str()).then_some(id))
            .unwrap()
    };
    let parent = id("parent");
    let area = id("area");
    let listener = id("listener");
    assert!(runtime.is_visible_pointer_area(area));
    assert!(!runtime.is_visible_visual(area));
    assert_eq!(runtime.with_visible_pointer_areas(|areas| areas.count()), 0);
    runtime.advance_current_pose(Duration::ZERO)?;
    let (id, shape, transform) = runtime.with_visible_pointer_areas(|areas| areas.next().unwrap());
    assert_eq!(
        (id, shape),
        (
            area,
            PointerArea::Rectangle {
                half_size: Vec2::new(1.0, 2.0)
            }
        )
    );
    assert_eq!(transform.w_axis.truncate(), Vec3::new(2.0, 5.0, 0.0));
    runtime.set_subtree_visible(parent, false)?;
    assert!(!runtime.is_visible_pointer_area(area));
    runtime.advance_current_pose(Duration::ZERO)?;
    assert_eq!(runtime.with_visible_pointer_areas(|areas| areas.count()), 0);

    let instances = attach_runtime_components(
        &mut runtime,
        &project,
        scene,
        &ids,
        definition,
        (&mut surfaces, &mut skins),
        &mut Default::default(),
    )?;
    assert!(!instances.physics.has_planar && !instances.physics.has_spatial);
    assert!(runtime.enable_visual_pointer_events());
    const TICK: Duration = Duration::from_nanos(16_666_667);
    runtime.advance_current_pose(TICK)?;
    let (original, shape, transform) =
        runtime.with_visible_pointer_areas(|areas| areas.next().unwrap());
    assert_eq!(
        shape,
        PointerArea::Box {
            half_size: Vec3::new(2.0, 1.0, 3.0)
        }
    );
    assert!(
        transform
            .w_axis
            .truncate()
            .abs_diff_eq(Vec3::new(9.0, 2.0, 0.0), 1e-5)
    );
    assert!(
        transform
            .transform_vector3(Vec3::X)
            .abs_diff_eq(2.0 * Vec3::Y, 1e-5)
    );
    assert!(runtime.with_render_world(|world| world.instances().is_empty()));
    assert_eq!(
        runtime.spawned_visual_pointer_address(original),
        Some((1, 2))
    );
    assert_eq!(runtime.spawned_visual_pointer_entity(1, 2), Some(original));
    runtime.set_visual_pointer_target(Some(original));
    runtime.advance_current_pose(TICK)?;
    assert!(!runtime.is_visible_pointer_area(original));
    assert_eq!(runtime.spawned_visual_pointer_entity(1, 2), None);
    let (replacement, _, transform) =
        runtime.with_visible_pointer_areas(|areas| areas.next().unwrap());
    assert_ne!(replacement, original);
    assert_eq!(
        runtime.spawned_visual_pointer_address(replacement),
        Some((2, 2))
    );
    assert!(
        transform
            .w_axis
            .truncate()
            .abs_diff_eq(Vec3::new(-4.0, 2.0, 0.0), 1e-5)
    );
    runtime.set_visual_pointer_target(Some(replacement));
    runtime.advance_current_pose(TICK)?;
    assert_eq!(runtime.luau_fault(listener), None);
    Ok(())
}

#[test]
fn script_prefab_binding_spawns_nested_visible_members_through_play() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("spawn.luau"),
        r#"--!strict
--@property {"name":"pickup","type":"prefab","default":null}
local instance
return function(tick)
    if tick == 1 then
        instance = assert(world.spawn(script.pickup, {x=0.5,y=0,z=0}))
        assert(instance:translation() == nil)
        assert(world.spawn('unassigned', {x=0,y=0,z=0}) == nil)
    elseif tick == 2 then
        assert(instance:translation().x == 0.5)
        assert(world.despawn(instance))
    elseif tick == 3 then
        assert(instance:translation() == nil)
    end
    return {}
end
"#,
    )?;
    fs::write(root.path().join("project.json"), br#"{
      "version":1,"title":"Spawn workshop","default_scene":"room",
      "prefabs":{
        "bit":{"version":1,"entities":[{"id":"top","name":"Top","visual":{"type":"cube"},"transform":{"translation":[0,0.5,0],"scale":[0.25,0.25,0.25]}}]},
        "pickup":{"version":1,"entities":[{"id":"frame","name":"Frame","visual":{"type":"cube"},"transform":{"scale":[0.5,0.5,0.5]}}],"instances":[{"anchor":"frame","prefab":"bit"}]},
        "unassigned":{"version":1,"entities":[]}},
      "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{"type":"entities","entities":[{
         "id":"listener","name":"Listener","components":[{"type":"zeph/luau-script","version":1,"fields":{
         "source":"script/spawn","script_property/script/spawn/pickup":{"type":"prefab","value":"pickup"}}}]}]}}]}
    "#)?;
    let project = Project::load(root.path())?;
    let extent = Extent {
        width: 640,
        height: 480,
    };
    let mut previous_root = None;
    for _ in 0..2 {
        let mut scene = SceneRenderer::new(&project, 0)?;
        assert!(scene.supports_action_replay(&project));
        assert!(scene.requires_input_tick_simulation());
        let vertices = |scene: &mut SceneRenderer, millis| -> Result<_> {
            Ok(scene
                .frame_at_current_pose(&project, extent, Duration::from_millis(millis))?
                .vertices
                .len())
        };
        let before = vertices(&mut scene, 0)?;
        assert_eq!(scene.spawned_hierarchy_revision(), 0);
        let spawned = vertices(&mut scene, 17)?;
        assert_eq!(scene.entity_script_fault("listener"), None);
        assert_eq!(spawned, before + 72);
        assert_eq!(scene.spawned_hierarchy_revision(), 1);
        let mut rows = Vec::new();
        scene.visit_spawned_hierarchy(|row| {
            rows.push((
                row.entity,
                row.parent,
                row.name.to_owned(),
                row.source.to_owned(),
                row.instance,
            ));
        });
        assert_eq!(rows.len(), 3);
        let root = rows[0].0;
        assert_ne!(previous_root, Some(root));
        previous_root = Some(root);
        assert_eq!(rows[0].1, None);
        assert_eq!((rows[1].1, rows[1].2.as_str()), (Some(root), "Frame"));
        assert_eq!((rows[2].1, rows[2].2.as_str()), (Some(rows[1].0), "Top"));
        assert!(rows.iter().all(|row| row.3 == "pickup" && row.4 == 1));
        assert_eq!(vertices(&mut scene, 34)?, before);
        assert_eq!(scene.spawned_hierarchy_revision(), 2);
        scene.visit_spawned_hierarchy(|_| panic!("retired prefab remains visible"));
        assert_eq!(vertices(&mut scene, 50)?, before);
        assert_eq!(scene.spawned_hierarchy_revision(), 2);
        assert_eq!(scene.entity_script_fault("listener"), None);
    }
    Ok(())
}

#[test]
fn script_prefab_vertex_capacity_reserves_world_outlines_independently_of_the_hud() -> Result<()> {
    let project = Project::read_manifest(
        br#"{
      "version":1,"title":"Spawn budget","default_scene":"room",
      "runtime_ui_overrides":{"ui/room":{"schema_version":3,"nodes":[
         {"id":1,"kind":{"type":"label"},"text":"ABCDE"}]}},
      "scenes":[{"id":"room","title":"Room","background":[0,0,0],
        "runtime_ui":{"document":"ui/room","font":"texture/canvas-font"},
        "geometry":{"type":"entities","entities":[{"id":"box","name":"Box","visual":{"type":"cube"},
            "components":[{"type":"zeph/outline","version":1,"fields":{"enabled":false}}]}]}}]}
    "#
        .as_slice(),
    )?;
    let scene = &project.scenes[0];
    let entities = scene.entities().unwrap();
    let remaining = project.remaining_spawn_vertices(entities)?;
    assert_eq!(remaining, zeph_rhi::MAX_VERTICES - 2 * 36);
    let packed = project.indexed_spawn_capacity(entities, scene.hdr())?;
    assert_eq!(packed.streamed_vertices, zeph_rhi::MAX_VERTICES - 36);
    assert_eq!(
        packed.expanded_indices,
        2 * zeph_rhi::MAX_AUTHORED_INDEX_COUNT - 36
    );
    let branch = project.indexed_spawn_cost(entities, scene.hdr())?;
    assert_eq!(branch.streamed_vertices, 36);
    assert_eq!(branch.expanded_indices, 36);
    Ok(())
}

#[test]
fn script_prefab_physics_pickups_contact_sensors_and_retire_their_branch() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(
        scripts.join("pickup.luau"),
        r#"--!strict
--@property {"name":"pickup","type":"prefab","default":null}
local instance, participant, collected_tick
local collected, exits = 0, 0
return function(tick, _, _, _, gameplay)
    if tick == 1 then
        instance = assert(world.spawn(script.pickup, {x=0,y=2,z=0}))
        assert(instance:translation() == nil)
    elseif tick == 2 then
        assert(instance:translation().y == 2)
    end
    if collected_tick and tick > collected_tick then
        assert(instance:translation() == nil and participant:translation() == nil)
    end
    for _, contact in ipairs(gameplay.triggers) do
        assert(contact.trigger == "gate")
        if contact.phase == "entered" then
            assert(collected == 0)
            participant = assert(contact.actor)
            assert(participant:translation().y < -1)
            assert(world.despawn(instance))
            collected += 1
            collected_tick = tick
        else
            assert(collected == 1 and contact.phase == "exited")
            assert(contact.trigger_entity ~= nil)
            assert(contact.actor == (if tick == collected_tick then participant else nil))
            exits += 1
        end
    end
    return {{1,collected,exits,0}}
end
"#,
    )?;
    for planar in [true, false] {
        let body = if planar {
            "zeph/rigid-body-2d"
        } else {
            "zeph/rigid-body-3d"
        };
        let collider = if planar {
            "zeph/box-collider-2d"
        } else {
            "zeph/box-collider-3d"
        };
        let gate = if planar {
            json!({"type":collider,"version":1,"fields":{"sensor":true}})
        } else {
            json!({"type":"zeph/box-trigger-3d","version":1})
        };
        let definition = json!({
            "version":1,"title":"Pickup drop","default_scene":"room",
            "prefabs":{"pickup":{"version":1,"entities":[
                {"id":"shell","name":"Pickup shell","transform":{"rotation_degrees":[0,0,20]}},
                {"id":"body","name":"Pickup body","parent":"shell","visual":{"type":"cube"},
                    "transform":{"scale":[0.18,0.18,0.18]},
                    "components":[{"type":collider,"version":1},{"type":body,"version":1}]}
            ]}},
            "scenes":[{"id":"room","title":"Room","background":[0,0,0],"projection":
                if planar {"orthographic"} else {"perspective"},
                "geometry":{"type":"entities","entities":[
                    {"id":"listener","name":"Listener","components":[
                        {"type":"zeph/luau-script","version":1,"fields":{"source":"script/pickup",
                            "script_property/script/pickup/pickup":{"type":"prefab","value":"pickup"}}}]},
                    {"id":"gate","name":"Collector","transform":{"scale":[1,0.18,1]},
                        "components":[gate]}
                ]}}]
        });
        fs::write(root.path().join("project.json"), definition.to_string())?;
        let project = Project::load(root.path())?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        assert!(scene.requires_synchronized_actor_ticks());
        let extent = Extent {
            width: 640,
            height: 480,
        };
        let elapsed = |tick: u64| {
            Duration::from_nanos(
                ((tick + 1) * 1_000_000_000).div_ceil(u64::from(zeph_scene::FIXED_HZ)),
            )
        };
        for tick in 0..68 {
            scene.apply_input(&PlayerActions::default())?;
            advance_replay_tick(&mut scene, tick)?;
            assert_eq!(
                scene.entity_script_fault("listener"),
                None,
                "planar={planar}, tick {tick}"
            );
            if tick == 2 {
                assert_eq!(
                    scene
                        .frame_at_current_pose(&project, extent, elapsed(2))?
                        .vertex_count(),
                    36
                );
            }
        }
        assert!(
            scene
                .authored_translations()
                .any(|(name, position)| { name == "listener" && position == [1., 1., 0.] }),
            "planar={planar}"
        );
        assert_eq!(
            scene
                .frame_at_current_pose(&project, extent, elapsed(67))?
                .vertex_count(),
            0
        );
    }
    Ok(())
}
