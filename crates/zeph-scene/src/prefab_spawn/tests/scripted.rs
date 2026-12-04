use std::sync::Arc;

use super::*;
use zeph_gameplay::{
    runtime_entities::SpawnError,
    script_properties::{Field, Instance, Rule, Value},
};

#[test]
fn spawned_parallel_batch_respects_an_earlier_owner_retirement() -> Result<()> {
    let node = |parent, visual| PrefabSpawnNode {
        parent,
        local: LocalTransform::default(),
        visual,
        visual_transform: Default::default(),
        visible: true,
    };
    let mut scene = Runtime::default();
    let dispatcher = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.attach_luau(
        dispatcher,
        "dispatcher",
        r#"
        local owner
        return function(tick)
            if tick == 1 then
                owner = assert(world.spawn("owner", {x=0,y=0,z=0}))
            elseif tick == 2 then
                assert(world.despawn(owner))
            elseif tick == 3 then
                assert(owner:translation() == nil)
            end
            return {}
        end
        "#,
        0.0,
    )?;
    scene.set_prefab_spawn_capacity(20, 200);
    let owner = crate::SpawnedLuauRecipe::new(
        "owner",
        Arc::from(
            r#"
            return function()
                for i = 1, 4 do
                    assert(world.spawn("spark", {x=i,y=0,z=0}))
                end
                return {}
            end
            "#,
        ),
        0.0,
        None,
    )?;
    let spark = crate::SpawnedLuauRecipe::new(
        "spark",
        Arc::from("return function() error('canceled spawn ran') end"),
        0.0,
        None,
    )?;
    for (key, recipe, visual, prefabs, external) in [
        ("owner", owner, None, vec!["spark".into()], 0),
        ("spark", spark, Some(Visual::Cube), Vec::new(), 1),
    ] {
        scene.register_scripted_spawn_prefab(
            key,
            vec![node(None, visual)],
            if visual.is_some() { 36 } else { 0 },
            Some(external),
            ScriptRecipes {
                members: vec![ScriptMember {
                    node: 0,
                    name: key.into(),
                    recipe: ScriptRecipe::Luau(recipe),
                    prefabs,
                }],
                references: HashMap::new(),
                ..ScriptRecipes::default()
            },
        )?;
    }
    scene.enable_prefab_spawn_for(dispatcher, ["owner"])?;
    scene.advance_current_pose(Duration::from_millis(50))?;
    let events = scene.take_prefab_spawn_events();
    assert!(matches!(
        events.as_slice(),
        [
            PrefabSpawnEvent::Spawned { recipe: 0, .. },
            PrefabSpawnEvent::Retired { .. }
        ]
    ));
    assert!(scene.with_render_world(|world| world.instances().is_empty()));
    assert!(scene.luau_faults().next().is_none());
    assert!(
        scene
            .resources
            .get::<ScriptState>()
            .unwrap()
            .prefab_spawns
            .live
            .is_empty()
    );
    Ok(())
}

#[test]
fn spawned_script_ownership_releases_nested_prefabs_and_script_capacity() -> Result<()> {
    let node = |parent, visual| PrefabSpawnNode {
        parent,
        local: LocalTransform::default(),
        visual,
        visual_transform: Default::default(),
        visible: true,
    };
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.set_prefab_spawn_capacity(100, 1000);
    scene.attach_luau(owner, "launcher", "return function() return {} end", 0.0)?;
    scene.register_observed_spawn_prefab("spark", vec![node(None, Some(Visual::Cube))], 36, 1)?;
    let configuration = Instance::new(
        [Field {
            name: "spark".into(),
            rule: Rule::Prefab,
        }]
        .into(),
        vec![Value::Prefab(Some("spark".into()))],
    )
    .map_err(anyhow::Error::msg)?;
    let recipe = crate::SpawnedLuauRecipe::new(
        "pickup",
        Arc::from(
            r#"
        local spark, age = nil, 0
        return function()
            age += 1
            if age == 1 then
                spark = assert(world.spawn(script.spark, {x=4,y=0,z=0}))
                assert(spark:translation() == nil)
            elseif age == 2 then
                assert(spark:translation().x == 4)
            end
            return {}
        end
    "#,
        ),
        0.0,
        Some(configuration),
    )?;
    scene.register_scripted_spawn_prefab(
        "pickup",
        vec![node(None, None), node(Some(0), None)],
        0,
        Some(0),
        ScriptRecipes {
            members: vec![ScriptMember {
                node: 1,
                name: "Pickup behavior".into(),
                recipe: ScriptRecipe::Luau(recipe),
                prefabs: vec!["spark".into()],
            }],
            references: HashMap::new(),
            ..ScriptRecipes::default()
        },
    )?;
    scene.enable_prefab_spawn_for(owner, ["pickup"])?;
    scene.track_fixed_animation(
        "track retired prefabs",
        Vec::<EntityId>::new(),
        Default::default(),
        |_, _, _, _, _| {},
    );
    scene.observe_animation_prefab_commits::<Vec<EntityId>>(|retired, events, _| {
        for event in events {
            if let PrefabSpawnEvent::Retired { entities } = event {
                retired.extend(entities.iter().copied());
            }
        }
    });

    let (left, right) = {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        let spawns = &mut state.prefab_spawns;
        let a = spawns.spawn(owner, "pickup", Vec3::NEG_X)?;
        let b = spawns.spawn(owner, "pickup", Vec3::X)?;
        (a, b)
    };
    scene.advance_current_pose(Duration::from_nanos(50_000_000))?;
    let events = scene.take_prefab_spawn_events();
    let [
        PrefabSpawnEvent::Spawned {
            entities: first, ..
        },
        PrefabSpawnEvent::Spawned {
            entities: second, ..
        },
        PrefabSpawnEvent::Spawned {
            entities: left_spark,
            ..
        },
        PrefabSpawnEvent::Spawned {
            entities: right_spark,
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected both pickups and sparks")
    };
    assert!(scene.spawned_script_name(first[1]).is_some());
    assert!(scene.spawned_script_name(second[1]).is_some());
    assert_eq!(scene.luau_fault(first[1]), None);
    assert_eq!(scene.luau_fault(second[1]), None);
    {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        let spawns = &mut state.prefab_spawns;
        assert!(spawns.despawn(owner, left));
        assert!(!spawns.despawn(owner, spawns.owned[&first[1]][0]));
        for _ in 2..crate::MAX_ENTITY_SCRIPTS - 1 {
            spawns.spawn(owner, "pickup", Vec3::ZERO)?;
        }
        assert_eq!(
            spawns.spawn(owner, "pickup", Vec3::ZERO),
            Err(SpawnError::Capacity)
        );
    }
    scene.advance_current_pose(Duration::from_nanos(16_666_667))?;
    assert!(scene.spawned_script_name(first[1]).is_none());
    assert!(scene.spawned_script_name(second[1]).is_some());
    assert_eq!(scene.local_translation(left_spark[0]), None);
    assert_eq!(scene.local_translation(right_spark[0]), Some(Vec3::X * 4.0));
    assert_eq!(scene.luau_fault(second[1]), None);
    let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
    assert!(!state.prefab_spawns.live.contains_key(&left));
    assert!(state.prefab_spawns.live.contains_key(&right));
    assert!(
        state
            .prefab_spawns
            .spawn(owner, "pickup", Vec3::ZERO)
            .is_ok()
    );
    assert_eq!(
        state.prefab_spawns.spawn(owner, "pickup", Vec3::ZERO),
        Err(SpawnError::Capacity)
    );
    drop(state);
    let retired = |scene: &Runtime| scene.read_fixed_gameplay::<Vec<EntityId>, _>(Vec::clone);
    assert_eq!(
        retired(&scene).unwrap(),
        [first[0], first[1], left_spark[0]]
    );
    scene.reject_observed_prefab(second[0])?;
    assert_eq!(scene.local_translation(second[0]), None);
    assert_eq!(scene.local_translation(right_spark[0]), None);
    assert_eq!(
        retired(&scene).unwrap(),
        [first[0], first[1], left_spark[0], right_spark[0]]
    );
    Ok(())
}
