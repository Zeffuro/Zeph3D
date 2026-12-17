use std::time::Duration;

use super::*;
use crate::PointerArea;

#[cfg(feature = "luau")]
mod scripted;

fn workshop() -> Result<(Runtime, EntityId)> {
    let node = |parent, translation, visual| PrefabSpawnNode {
        parent,
        local: LocalTransform {
            translation,
            ..LocalTransform::default()
        },
        visual,
        visual_transform: VisualTransform::default(),
        visible: true,
    };
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.set_prefab_spawn_capacity(4, 72);
    scene.register_spawn_prefab(
        "crate",
        vec![
            node(None, Vec3::ZERO, None),
            node(Some(0), Vec3::Y, Some(Visual::Cube)),
        ],
        36,
    )?;
    scene.enable_prefab_spawn_for(owner, ["crate"])?;
    Ok((scene, owner))
}

#[test]
fn retiring_a_prefab_reindexes_surviving_pose_samples() -> Result<()> {
    let (mut scene, owner) = workshop()?;
    for _ in 0..7 {
        scene.spawn(None, LocalTransform::default(), None, None)?;
    }
    let first = {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        let spawns = &mut state.prefab_spawns;
        let first = spawns.spawn(owner, "crate", Vec3::X)?;
        spawns.spawn(owner, "crate", Vec3::Z)?;
        first
    };
    let step = Duration::from_millis(17);
    scene.advance_current_pose(step)?;
    let [retired, survivor] =
        scene.with_render_world(|world| [world.instances()[0].entity, world.instances()[1].entity]);
    let mut retired_slot = crate::VisualSlot::default();
    let mut survivor_slot = crate::VisualSlot::default();
    {
        let read = scene.visual_transform_reader();
        assert!(read(retired, &mut retired_slot).is_some());
        assert!(read(survivor, &mut survivor_slot).is_some());
    }
    let host = scene.spawn(Some(owner), LocalTransform::default(), None, None)?;
    scene.insert_component(host, 42_u32)?;
    {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        assert!(state.prefab_spawns.despawn(owner, first));
    }
    scene.advance_current_pose(step)?;
    assert!(scene.extracted_transform(retired).is_none());
    let read = scene.visual_transform_reader();
    assert!(read(retired, &mut retired_slot).is_none());
    assert_eq!(
        read(survivor, &mut survivor_slot)
            .unwrap()
            .w_axis
            .truncate(),
        Vec3::Z + Vec3::Y
    );
    assert_eq!(
        scene.extracted_visual_position(survivor),
        Some(Vec3::Z + Vec3::Y)
    );
    let extraction = scene.resources.get::<Extraction>().unwrap();
    assert_eq!(extraction.local_samples.len(), extraction.nodes.len());
    for (index, node) in extraction.nodes.iter().enumerate() {
        assert_eq!(scene.world.get::<Pose>(node.entity)?.node_index, index);
        assert_eq!(
            extraction.local_samples[index].is_some(),
            node.entity != host
        );
    }
    Ok(())
}

#[test]
fn packed_prefab_spawn_reserves_independent_draw_budgets_until_commit() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.set_prefab_spawn_capacity(
        4,
        PrefabDrawBudget {
            streamed_vertices: 6,
            expanded_indices: 36,
            blend_pairs: 1,
            movement_trail_segments: 1,
            ..Default::default()
        },
    );
    for (key, visual, draw) in [
        (
            "cube",
            Visual::Cube,
            PrefabDrawBudget {
                expanded_indices: 12,
                blend_pairs: 1,
                movement_trail_segments: 1,
                ..Default::default()
            },
        ),
        (
            "sprite",
            Visual::Sprite(0),
            PrefabDrawBudget {
                streamed_vertices: 6,
                ..Default::default()
            },
        ),
        (
            "opaque",
            Visual::Cube,
            PrefabDrawBudget {
                expanded_indices: 24,
                ..Default::default()
            },
        ),
    ] {
        scene.register_spawn_prefab_with_attachments(
            key,
            vec![PrefabSpawnNode {
                parent: None,
                local: LocalTransform::default(),
                visual: Some(visual),
                visual_transform: VisualTransform::default(),
                visible: true,
            }],
            draw,
            None,
            ScriptRecipes::default(),
            SpawnedAttachments::default(),
        )?;
    }
    scene.enable_prefab_spawn_for(owner, ["cube", "sprite", "opaque"])?;
    let cube = {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        let spawn = &mut state.prefab_spawns;
        let checkpoint = spawn.checkpoint();
        spawn.spawn(owner, "cube", Vec3::ZERO)?;
        assert_eq!(
            spawn.spawn(owner, "cube", Vec3::ZERO),
            Err(SpawnError::Capacity)
        );
        spawn.rollback(checkpoint);
        let cube = spawn.spawn(owner, "cube", Vec3::ZERO)?;
        spawn.spawn(owner, "sprite", Vec3::ZERO)?;
        spawn.spawn(owner, "opaque", Vec3::ZERO)?;
        assert_eq!(
            spawn.spawn(owner, "sprite", Vec3::ZERO),
            Err(SpawnError::Capacity)
        );
        cube
    };
    scene.advance_current_pose(Duration::from_millis(17))?;
    {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        let spawn = &mut state.prefab_spawns;
        assert!(spawn.despawn(owner, cube));
        assert_eq!(
            spawn.spawn(owner, "cube", Vec3::ZERO),
            Err(SpawnError::Capacity)
        );
    }
    scene.advance_current_pose(Duration::from_millis(17))?;
    let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
    let spawn = &mut state.prefab_spawns;
    assert_ne!(spawn.spawn(owner, "cube", Vec3::ZERO)?, cube);
    assert_eq!(
        spawn.spawn(owner, "opaque", Vec3::ZERO),
        Err(SpawnError::Capacity)
    );
    assert_eq!(
        spawn.spawn(owner, "sprite", Vec3::ZERO),
        Err(SpawnError::Capacity)
    );
    Ok(())
}

#[test]
fn packed_prefab_spawn_charges_each_live_deformation_span() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.set_prefab_spawn_capacity(
        8,
        PrefabDrawBudget {
            expanded_indices: 80,
            ..Default::default()
        },
    );
    let packed = PrefabPackedBudget {
        vertices: 3,
        indices: 3,
        draws: 1,
        groups: 1,
    };
    scene.register_spawn_prefab_with_attachments(
        "skin",
        vec![PrefabSpawnNode {
            parent: None,
            local: LocalTransform::default(),
            visual: Some(Visual::SkinnedEntity(0)),
            visual_transform: VisualTransform::default(),
            visible: true,
        }],
        PrefabDrawBudget {
            expanded_indices: 3,
            packed,
            ..Default::default()
        },
        None,
        ScriptRecipes::default(),
        SpawnedAttachments::default(),
    )?;
    scene.set_prefab_packed_capacity(packed);
    scene.enable_prefab_spawn_for(owner, ["skin"])?;
    let first = {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        let spawn = &mut state.prefab_spawns;
        let first = spawn.spawn(owner, "skin", Vec3::ZERO)?;
        assert_eq!(
            spawn.spawn(owner, "skin", Vec3::ZERO),
            Err(SpawnError::Capacity)
        );
        first
    };
    scene.advance_current_pose(Duration::from_millis(17))?;
    {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        let spawn = &mut state.prefab_spawns;
        assert!(spawn.despawn(owner, first));
        assert_eq!(
            spawn.spawn(owner, "skin", Vec3::ZERO),
            Err(SpawnError::Capacity)
        );
    }
    scene.advance_current_pose(Duration::from_millis(17))?;
    let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
    assert_ne!(state.prefab_spawns.spawn(owner, "skin", Vec3::ZERO)?, first);
    Ok(())
}

#[test]
fn spawned_visual_yaw_uses_the_prefab_model_basis_for_each_copy() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.set_prefab_spawn_capacity(4, 72);
    scene.register_observed_spawn_prefab(
        "crate",
        vec![
            PrefabSpawnNode {
                parent: None,
                local: LocalTransform::default(),
                visual: Some(Visual::Mesh(0)),
                visual_transform: VisualTransform::new(Vec3::X, 90.0)?,
                visible: true,
            },
            PrefabSpawnNode {
                parent: Some(0),
                local: LocalTransform {
                    translation: Vec3::Z,
                    ..Default::default()
                },
                visual: None,
                visual_transform: VisualTransform::default(),
                visible: true,
            },
        ],
        36,
        0,
    )?;
    scene.enable_prefab_spawn_for(owner, ["crate"])?;
    let positions = [Vec3::NEG_X, Vec3::X];
    {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        for position in positions {
            state.prefab_spawns.spawn(owner, "crate", position)?;
        }
    }
    scene.advance_current_pose(Duration::from_millis(17))?;
    let events = scene.take_prefab_spawn_events();
    assert_eq!(events.len(), positions.len());
    for (event, position) in events.iter().zip(positions) {
        let PrefabSpawnEvent::Spawned { entities, .. } = event else {
            panic!("expected a spawned prefab");
        };
        let model = scene.extracted_visual_transform(entities[0]).unwrap();
        assert_eq!(model.w_axis.truncate(), position + Vec3::X);
        assert!(model.transform_vector3(Vec3::Z).abs_diff_eq(Vec3::X, 1e-6));
        assert_eq!(scene.fixed_visual_transform(entities[0]), Some(model));
        assert_eq!(
            scene
                .extracted_transform(entities[1])
                .unwrap()
                .w_axis
                .truncate(),
            position + Vec3::Z
        );
    }
    Ok(())
}

#[test]
fn failed_spawned_component_releases_the_whole_unpublished_branch() -> Result<()> {
    struct CrateLabel(f32);
    struct Seal;

    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.set_prefab_spawn_capacity(4, 0);
    let node = |parent| PrefabSpawnNode {
        parent,
        local: LocalTransform::default(),
        visual: None,
        visual_transform: VisualTransform::default(),
        visible: true,
    };
    scene.register_spawn_prefab_with_components(
        "crate",
        vec![node(None), node(Some(0))],
        0,
        Some(0),
        ScriptRecipes::default(),
        vec![
            SpawnedComponent::new(0, |[x, _, _]| Ok(CrateLabel(x))),
            SpawnedComponent::new(1, |_| {
                Ok(PointerArea::Box {
                    half_size: Vec3::ONE,
                })
            }),
            SpawnedComponent::new(0, |[x, _, _]| {
                ensure!(x > 0., "invalid crate seal");
                Ok(Seal)
            }),
        ],
    )?;
    scene.enable_prefab_spawn_for(owner, ["crate"])?;
    let (good, bad) = {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        (
            state.prefab_spawns.spawn(owner, "crate", Vec3::X)?,
            state.prefab_spawns.spawn(owner, "crate", Vec3::NEG_X)?,
        )
    };
    let error = scene
        .advance_current_pose(Duration::from_millis(17))
        .unwrap_err();
    assert!(
        error.to_string().contains("invalid crate seal"),
        "{error:#}"
    );
    let events = scene.take_prefab_spawn_events();
    let [PrefabSpawnEvent::Spawned { entities, .. }] = events.as_slice() else {
        panic!("one successfully sealed branch");
    };
    assert_eq!(entities.len(), 2);
    assert_eq!(scene.world.len(), 3);
    assert_eq!(scene.component::<CrateLabel>(entities[0]).unwrap().0, 1.);
    let mut areas = scene.world.query::<PointerArea>();
    assert_eq!(
        areas.iter().map(|(id, _)| id).collect::<Vec<_>>(),
        [entities[1]]
    );
    assert_eq!(scene.spawned_hierarchy_revision(), 1);
    let mut rows = Vec::new();
    scene.visit_spawned_hierarchy(|row| rows.push((row.entity, row.parent)));
    assert_eq!(
        rows,
        [(entities[0], None), (entities[1], Some(entities[0]))]
    );
    let state = scene.resources.get::<ScriptState>().unwrap();
    assert!(state.prefab_spawns.live.contains_key(&good));
    assert!(!state.prefab_spawns.live.contains_key(&bad));
    assert_eq!(state.prefab_spawns.reserved.nodes, 2);
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn script_prefab_spawns_and_retires_complete_hierarchies_during_catch_up() -> Result<()> {
    let (mut scene, owner) = workshop()?;
    let fault = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.enable_prefab_spawn_for(fault, ["crate"])?;
    scene.attach_luau(
        fault,
        "faulting-spawner",
        r#"
        return function()
            assert(world.spawn('crate', {x = 30, y = 0, z = 0}))
            error('discard spawn')
        end
    "#,
        0.,
    )?;
    scene.attach_luau(
        owner,
        "spawner",
        r#"
        local first, second, replacement, first_child
        local function spawn(id, x) return world.spawn(id, {x = x, y = 0, z = 0}) end
        return function(tick)
            if tick == 1 then
                assert(spawn('unassigned', 0) == nil)
                assert(spawn('crate', 0/0) == nil)
                first = assert(spawn('crate', -3))
                second = assert(spawn('crate', 4))
                assert(first ~= second and first:translation() == nil)
                assert(first:child(1) == nil)
                assert(spawn('crate', 7) == nil)
            elseif tick == 2 then
                assert(first:translation().x == -3 and second:translation().x == 4)
                first_child = assert(first:child(1))
                assert(first_child.transform.translation.y == 1 and first:child(2) == nil)
                assert(world.despawn(first) and not world.despawn(first))
            elseif tick == 3 then
                assert(first:translation() == nil and not world.despawn(first))
                assert(first_child.transform == nil and first:child(1) == nil)
                replacement = assert(spawn('crate', 8))
                assert(replacement ~= first and replacement:translation() == nil)
            elseif tick == 4 then
                assert(first:translation() == nil and second:translation().x == 4)
                assert(replacement:translation().x == 8)
                assert(replacement:child(1) ~= first_child)
            end
            return {}
        end
    "#,
        0.,
    )?;
    scene.advance_current_pose(Duration::from_nanos(66_666_667))?;
    assert_eq!(scene.luau_fault(owner), None);
    assert!(scene.luau_fault(fault).unwrap().contains("discard spawn"));
    let rendered = scene.with_render_world(|world| {
        world
            .instances()
            .iter()
            .map(|instance| instance.transform.w_axis.truncate())
            .collect::<Vec<_>>()
    });
    assert_eq!(rendered, [Vec3::new(4., 1., 0.), Vec3::new(8., 1., 0.)]);
    Ok(())
}

#[cfg(feature = "wasm")]
#[test]
fn script_prefab_wasm_observes_commit_and_releases_the_same_handle() -> Result<()> {
    let (mut scene, owner) = workshop()?;
    let guest = crate::EntityWasmModule::compile(&wat::parse_str(
        r#"
        (module
            (import "zeph_prefab_spawn_v1" "spawn" (func $spawn (param i32 i32 f32 f32 f32 i32) (result i32)))
            (import "zeph_prefab_spawn_v1" "despawn" (func $despawn (param i64) (result i32)))
            (import "zeph_runtime_entities_v1" "translation" (func $position (param i64 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 0) "crate")
            (global $entity (mut i64) (i64.const 0))
            (func (export "abi_version") (result i32) (i32.const 1))
            (func (export "update") (param $tick i64)
                (if (i64.eq (local.get $tick) (i64.const 1)) (then
                    (if (i32.ne (call $spawn (i32.const 0) (i32.const 5) (f32.const 7) (f32.const 0) (f32.const 0) (i32.const 64)) (i32.const 1)) (then unreachable))
                    (global.set $entity (i64.load (i32.const 64)))
                    (if (call $position (global.get $entity) (i32.const 80) (i32.const 12)) (then unreachable))
                ))
                (if (i64.eq (local.get $tick) (i64.const 2)) (then
                    (if (i32.eqz (call $position (global.get $entity) (i32.const 80) (i32.const 12))) (then unreachable))
                    (if (f32.ne (f32.load (i32.const 80)) (f32.const 7)) (then unreachable))
                    (if (i32.eqz (call $despawn (global.get $entity))) (then unreachable))
                ))
                (if (i64.eq (local.get $tick) (i64.const 3)) (then
                    (if (call $position (global.get $entity) (i32.const 80) (i32.const 12)) (then unreachable))
                ))))
    "#,
    )?)?;
    scene.attach_wasm(owner, &guest)?;
    scene.advance_current_pose(Duration::from_millis(17))?;
    assert_eq!(scene.with_render_world(|world| world.instances().len()), 1);
    let member = scene.with_render_world(|world| world.instances()[0].entity);
    assert!(
        scene
            .spawn(Some(member), LocalTransform::default(), None, None)
            .is_err()
    );
    scene.advance_current_pose(Duration::from_millis(34))?;
    assert_eq!(scene.wasm_fault(owner), None);
    assert_eq!(scene.with_render_world(|world| world.instances().len()), 0);
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn script_prefab_observed_rejection_releases_only_that_branch() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.set_prefab_spawn_capacity(2, 72);
    let outline = OutlineStyle {
        enabled: false,
        width: 3.0,
        color: [0.2, 0.4, 0.6],
        pixelated: false,
        on_hover: false,
    };
    scene.register_spawn_prefab_with_attachments(
        "crate",
        vec![PrefabSpawnNode {
            parent: None,
            local: LocalTransform::default(),
            visual: Some(Visual::Cube),
            visual_transform: VisualTransform::default(),
            visible: true,
        }],
        36,
        Some(7),
        ScriptRecipes::default(),
        SpawnedAttachments {
            components: vec![SpawnedComponent::new(0, |_| {
                Ok(PointerArea::Box {
                    half_size: Vec3::ONE,
                })
            })],
            outlines: vec![(0, outline)],
        },
    )?;
    scene.enable_prefab_spawn_for(owner, ["crate"])?;
    scene.attach_luau(
        owner,
        "rollback",
        r#"
        local rejected, survivor
        local function spawn(x) return assert(world.spawn('crate', {x=x, y=0, z=0})) end
        return function(tick)
            if tick == 1 then
                rejected, survivor = spawn(-1), spawn(1)
            elseif tick == 2 then
                assert(rejected:translation() == nil and not world.despawn(rejected))
                assert(rejected.outline == nil)
                assert(survivor:translation().x == 1)
                assert(survivor.outline.width == 5)
                spawn(2)
            end
            return {}
        end
    "#,
        0.,
    )?;
    scene.advance_current_pose(Duration::from_millis(17))?;
    let events = scene.take_prefab_spawn_events();
    let [
        PrefabSpawnEvent::Spawned {
            recipe: 7,
            tick: 1,
            position,
            entities,
        },
        PrefabSpawnEvent::Spawned {
            entities: survivors,
            ..
        },
    ] = events.as_slice()
    else {
        anyhow::bail!("expected both observed branches in request order");
    };
    assert_eq!(*position, -Vec3::X);
    assert!(scene.is_visible_pointer_area(entities[0]));
    let updated = OutlineStyle {
        width: 5.0,
        ..outline
    };
    {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        for &entity in &[entities[0], survivors[0]] {
            assert_eq!(state.outlines.get(entity), Some(outline));
            state.outlines.update(entity, updated);
        }
    }
    scene.reject_observed_prefab(entities[0])?;
    let mut changes = Vec::new();
    scene.drain_script_outline_changes(|id, style| changes.push((id, style)));
    assert_eq!(changes, [(survivors[0], updated)]);
    assert!(scene.local_translation(entities[0]).is_none());
    assert!(!scene.is_visible_pointer_area(entities[0]));
    assert_eq!(scene.with_visible_pointer_areas(|areas| areas.count()), 1);
    scene.advance_current_pose(Duration::ZERO)?;
    scene.with_render_world(|world| {
        assert_eq!(world.tick(), 1);
        assert_eq!(world.instances().len(), 1);
        assert_eq!(world.instances()[0].entity, survivors[0]);
    });
    scene.advance_current_pose(Duration::from_millis(17))?;
    assert_eq!(scene.luau_fault(owner), None);
    assert!(matches!(
        scene.take_prefab_spawn_events().as_slice(),
        [PrefabSpawnEvent::Spawned { recipe: 7, .. }]
    ));
    let rendered = scene.with_render_world(|world| {
        world
            .instances()
            .iter()
            .map(|instance| instance.transform.w_axis.x)
            .collect::<Vec<_>>()
    });
    assert_eq!(rendered, [1., 2.]);
    Ok(())
}
