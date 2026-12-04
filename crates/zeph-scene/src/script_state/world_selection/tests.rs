use std::time::Duration;

use anyhow::Result;
use glam::Vec3;

use super::{Runtime, ScriptState};
use crate::{
    LocalTransform,
    prefab_spawn::{PrefabSpawnEvent, PrefabSpawnNode},
};

#[test]
fn world_selection_shares_activation_once_and_discards_retired_handles() -> Result<()> {
    const TICK: Duration = Duration::from_nanos(16_666_667);
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.set_prefab_spawn_capacity(1, 0);
    scene.register_observed_spawn_prefab(
        "target",
        vec![PrefabSpawnNode {
            parent: None,
            local: LocalTransform::default(),
            visual: None,
            visual_transform: Default::default(),
            visible: true,
        }],
        0,
        0,
    )?;
    scene.enable_prefab_spawn_for(owner, ["target"])?;
    #[cfg(feature = "luau")]
    scene.attach_luau(
        owner,
        "selection",
        r#"
        local retained
        return function(tick, _, _, _, gameplay)
            local selection = gameplay.world_selection
            assert(#gameplay.visual_pointer_events == 0)
            if tick == 2 then
                retained = assert(selection.focused)
                assert(selection.activated == retained and retained:translation().x == 1)
            elseif tick == 3 then
                assert(selection.focused == retained and selection.activated == nil)
            else
                assert(selection.focused == nil and selection.activated == nil)
                if tick == 4 then assert(retained:translation() == nil) end
            end
            return {}
        end
        "#,
        0.0,
    )?;
    #[cfg(feature = "wasm")]
    let guest = {
        let guest = scene.spawn(None, LocalTransform::default(), None, None)?;
        let module = crate::EntityWasmModule::compile(&wat::parse_str(
            r#"(module
            (import "zeph_world_selection_v1" "focused" (func $focus (result i64)))
            (import "zeph_world_selection_v1" "activated" (func $activate (result i64)))
            (import "zeph_runtime_entities_v1" "translation" (func $pos (param i64 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (global $retained (mut i64) (i64.const 0))
            (func $assert (param i32) (if (i32.eqz (local.get 0)) (then unreachable)))
            (func (export "abi_version") (result i32) (i32.const 1))
            (func (export "update") (param $tick i64)
                (if (i64.eq (local.get $tick) (i64.const 2)) (then
                    (global.set $retained (call $focus))
                    (call $assert (i64.ne (global.get $retained) (i64.const 0)))
                    (call $assert (i64.eq (call $activate) (global.get $retained)))
                    (call $assert (call $pos (global.get $retained) (i32.const 0) (i32.const 12)))
                    (call $assert (f32.eq (f32.load (i32.const 0)) (f32.const 1))))
                (else
                    (call $assert (i64.eqz (call $activate)))
                    (if (i64.eq (local.get $tick) (i64.const 3))
                        (then (call $assert (i64.eq (call $focus) (global.get $retained))))
                        (else (call $assert (i64.eqz (call $focus)))))
                    (if (i64.eq (local.get $tick) (i64.const 4)) (then
                        (call $assert (i32.eqz (call $pos (global.get $retained) (i32.const 0) (i32.const 12))))
                    ))
                ))
            )
            )"#,
        )?)?;
        scene.attach_wasm(guest, &module)?;
        guest
    };
    scene.enable_world_selection();
    scene
        .resources
        .get_mut::<ScriptState>()
        .unwrap()
        .prefab_spawns
        .spawn(owner, "target", Vec3::X)?;
    scene.advance_current_pose(TICK)?;
    let events = scene.take_prefab_spawn_events();
    let [PrefabSpawnEvent::Spawned { entities, .. }] = events.as_slice() else {
        anyhow::bail!("expected an observed target");
    };
    let target = entities[0];
    scene.set_world_selection(Some(target), Some(target));
    scene.advance_current_pose(TICK * 2)?;
    scene.reject_observed_prefab(target)?;
    scene.advance_current_pose(TICK)?;
    #[cfg(feature = "luau")]
    assert_eq!(scene.luau_fault(owner), None);
    #[cfg(feature = "wasm")]
    assert_eq!(scene.wasm_fault(guest), None);
    Ok(())
}
