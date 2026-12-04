use std::time::Duration;

use anyhow::Result;
use glam::Vec3;

use crate::{LocalTransform, Runtime};

const TICK: Duration = Duration::from_nanos(16_666_667);

#[cfg(feature = "luau")]
#[test]
fn visual_pointer_events_preserve_exit_when_a_spawned_visual_retires() -> Result<()> {
    use std::{collections::HashMap, sync::Arc};

    use crate::{
        SpawnedLuauRecipe, Visual,
        prefab_spawn::{PrefabSpawnNode, ScriptMember, ScriptRecipe, ScriptRecipes},
    };

    let mut scene = Runtime::default();
    assert!(!scene.enable_visual_pointer_events());
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.attach_luau(
        owner,
        "pointer owner",
        r#"
        local branch, retained
        return function(tick, _, _, _, gameplay)
            local rows = gameplay.visual_pointer_events
            if tick == 1 then
                assert(#rows == 0)
                branch = assert(world.spawn("pickup", {x=0,y=0,z=0}))
            elseif tick == 2 then
                assert(#rows == 1 and rows[1].phase == "entered")
                retained = assert(rows[1].entity)
                assert(retained:translation().x == 3)
            elseif tick == 3 then
                assert(#rows == 0)
                assert(world.despawn(branch))
                branch = assert(world.spawn("pickup", {x=9,y=0,z=0}))
            elseif tick == 4 then
                assert(#rows == 2 and rows[1].phase == "exited" and rows[2].phase == "entered")
                assert(rows[1].entity == nil and retained:translation() == nil)
                assert(rows[2].entity ~= retained and rows[2].entity:translation().x == 3)
                retained = rows[2].entity
            elseif tick == 5 then
                assert(#rows == 0)
            else
                assert(#rows == 1 and rows[1].phase == "exited" and rows[1].entity == retained)
            end
            return {{1,tick,0,0}}
        end
        "#,
        0.0,
    )?;
    let node = |parent, visual: Option<Visual>| PrefabSpawnNode {
        parent,
        local: LocalTransform {
            translation: visual.map_or(Vec3::ZERO, |_| 3.0 * Vec3::X),
            ..LocalTransform::default()
        },
        visual,
        visual_transform: Default::default(),
        visible: true,
    };
    let recipe = SpawnedLuauRecipe::new(
        "spawned observer",
        Arc::from(
            r#"
            return function(_, actors, _, _, gameplay)
                for _, row in gameplay.visual_pointer_events do
                    if row.phase == "entered" then
                        assert(row.entity:translation().x == 3)
                        return {{1,actors[1].x,1,0}}
                    end
                end
                return {}
            end
            "#,
        ),
        0.0,
        None,
    )?;
    scene.set_prefab_spawn_capacity(4, 72);
    scene.register_scripted_spawn_prefab(
        "pickup",
        vec![node(None, None), node(Some(0), Some(Visual::Cube))],
        36,
        None,
        ScriptRecipes {
            members: vec![ScriptMember {
                node: 0,
                name: "spawned observer".into(),
                recipe: ScriptRecipe::Luau(recipe),
                prefabs: Vec::new(),
            }],
            references: HashMap::new(),
            ..Default::default()
        },
    )?;
    scene.enable_prefab_spawn_for(owner, ["pickup"])?;
    assert!(scene.enable_visual_pointer_events());
    scene.advance_current_pose(TICK)?;
    let original = scene.spawned_visual_pointer_entity(1, 1).unwrap();
    assert_eq!(scene.spawned_visual_pointer_address(original), Some((1, 1)));
    assert_eq!(scene.spawned_visual_pointer_entity(1, 0), None);
    assert_eq!(scene.spawned_visual_pointer_entity(1, 2), None);
    let parent = |scene: &Runtime, entity| {
        let mut parent = None;
        scene.visit_spawned_hierarchy(|row| {
            if row.entity == entity {
                parent = row.parent;
            }
        });
        parent.unwrap()
    };
    let first_observer = parent(&scene, original);
    scene.set_visual_pointer_target(Some(original));
    scene.advance_current_pose(TICK)?;
    assert_eq!(scene.luau_fault(first_observer), None);
    assert_eq!(scene.local_translation(first_observer), Some(Vec3::Y));
    scene.advance_current_pose(TICK)?;
    assert_eq!(scene.spawned_visual_pointer_address(original), None);
    assert_eq!(scene.spawned_visual_pointer_entity(1, 1), None);
    let replacement = scene.spawned_visual_pointer_entity(2, 1).unwrap();
    assert_ne!(replacement, original);
    assert_eq!(
        scene.spawned_visual_pointer_address(replacement),
        Some((2, 1))
    );
    let observer = parent(&scene, replacement);
    scene.set_visual_pointer_target(Some(replacement));
    scene.advance_current_pose(TICK * 2)?;
    assert_eq!(scene.luau_fault(observer), None);
    assert_eq!(
        scene.local_translation(observer),
        Some(9.0 * Vec3::X + Vec3::Y)
    );
    scene.set_visual_pointer_target(None);
    scene.advance_current_pose(TICK)?;
    assert_eq!(scene.luau_fault(observer), None);
    assert_eq!(scene.luau_fault(owner), None);
    assert_eq!(scene.local_translation(owner), Some(6.0 * Vec3::X));
    Ok(())
}

#[cfg(feature = "wasm")]
#[test]
fn visual_pointer_events_are_shared_by_guest_systems_and_expire_after_one_tick() -> Result<()> {
    use crate::EntityWasmModule;

    let module = EntityWasmModule::compile(&wat::parse_str(
        r#"(module
        (import "zeph_visual_pointer_events_v1" "event_at" (func $event (param i32 i32 i32) (result i32)))
        (import "zeph_runtime_entities_v1" "translation" (func $translation (param i64 i32 i32) (result i32)))
        (import "zeph_v1" "move_actor" (func $move (param i32 f32 f32 f32)))
        (memory (export "memory") 1)
        (global $saved (mut i64) (i64.const 0))
        (func (export "abi_version") (result i32) i32.const 1)
        (func $assert (param i32) (if (i32.eqz (local.get 0)) (then unreachable)))
        (func $phase (param $index i32) (result i32)
            (if (result i32) (call $event (local.get $index) (i32.const 0) (i32.const 12))
                (then (i32.load (i32.const 0))) (else (i32.const 0))))
        (func (export "update") (param $tick i64)
            (if (i64.eq (local.get $tick) (i64.const 1)) (then
                (call $assert (i32.eq (call $phase (i32.const 0)) (i32.const 1)))
                (global.set $saved (i64.load (i32.const 4)))
                (call $assert (call $translation (global.get $saved) (i32.const 12) (i32.const 12)))
                (call $assert (f32.eq (f32.load (i32.const 12)) (f32.const 3)))
                (call $assert (i32.eqz (call $phase (i32.const 1))))))
            (if (i64.eq (local.get $tick) (i64.const 2)) (then
                (call $assert (i32.eqz (call $phase (i32.const 0))))))
            (if (i64.eq (local.get $tick) (i64.const 3)) (then
                (call $assert (i32.eq (call $phase (i32.const 0)) (i32.const 2)))
                (call $assert (i64.eq (i64.load (i32.const 4)) (global.get $saved)))
                (call $assert (i32.eq (call $phase (i32.const 1)) (i32.const 1)))
                (call $assert (i64.ne (i64.load (i32.const 4)) (global.get $saved)))
                (call $assert (i32.eqz (call $phase (i32.const 2))))))
            (call $move (i32.const 1) (f32.convert_i64_u (local.get $tick)) (f32.const 0) (f32.const 0))))"#,
    )?)?;
    for wasm_first in [false, true] {
        let mut scene = Runtime::default();
        let wasm = scene.spawn(None, LocalTransform::default(), None, None)?;
        if wasm_first {
            scene.attach_wasm(wasm, &module)?;
        }
        #[cfg(feature = "luau")]
        let luau = {
            let luau = scene.spawn(None, LocalTransform::default(), None, None)?;
            scene.attach_luau(
                luau,
                "pointer observer",
                r#"
                return function(tick, _, _, _, gameplay)
                    local rows = gameplay.visual_pointer_events
                    if tick == 1 then
                        assert(#rows == 1 and rows[1].phase == "entered")
                        assert(rows[1].entity:translation().x == 3)
                    elseif tick == 2 then
                        assert(#rows == 0)
                    else
                        assert(#rows == 2 and rows[1].phase == "exited" and rows[2].phase == "entered")
                        assert(rows[1].entity:translation().x == 3 and rows[2].entity:translation().x == 4)
                    end
                    return {{1,tick,0,0}}
                end
                "#,
                0.0,
            )?;
            luau
        };
        if !wasm_first {
            scene.attach_wasm(wasm, &module)?;
        }
        let mut target = |x| {
            scene.spawn(
                None,
                LocalTransform {
                    translation: x * Vec3::X,
                    ..LocalTransform::default()
                },
                None,
                None,
            )
        };
        let first = target(3.0)?;
        let second = target(4.0)?;
        assert!(scene.enable_visual_pointer_events());
        scene.set_visual_pointer_target(Some(second));
        scene.set_visual_pointer_target(Some(first));
        scene.advance_current_pose(TICK * 2)?;
        scene.set_visual_pointer_target(Some(second));
        scene.advance_current_pose(TICK)?;
        assert_eq!(scene.wasm_fault(wasm), None);
        assert_eq!(scene.local_translation(wasm), Some(3.0 * Vec3::X));
        #[cfg(feature = "luau")]
        {
            assert_eq!(scene.luau_fault(luau), None);
            assert_eq!(scene.local_translation(luau), Some(3.0 * Vec3::X));
        }
    }
    Ok(())
}
