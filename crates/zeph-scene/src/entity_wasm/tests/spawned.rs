use zeph_gameplay::script_properties::{Field, Rule, Value};

use super::*;

#[test]
fn spawned_wasm_recipe_rebinds_references_and_releases_faulted_instance() -> Result<()> {
    let bytes = wat::parse_str(
        r#"(module
        (import "zeph_entity_refs_v1" "resolve" (func $resolve (param i32 i32) (result i32)))
        (import "zeph_entity_refs_v1" "read" (func $read (param i32 i32 i32) (result i32)))
        (import "zeph_v1" "move_actor" (func $move (param i32 f32 f32 f32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "beacon")
        (global $age (mut f32) (f32.const 0))
        (func (export "abi_version") (result i32) i32.const 1)
        (func (export "update") (param i64)
            (local $target f32)
            (if (i32.ne (i32.const 3) (call $read
                (call $resolve (i32.const 0) (i32.const 6)) (i32.const 1) (i32.const 16)))
                (then unreachable))
            (local.set $target (f32.load (i32.const 16)))
            (global.set $age (f32.add (global.get $age) (f32.const 1)))
            (call $move (i32.const 1) (f32.add (local.get $target) (global.get $age))
                (f32.const 0) (f32.const 0))
            (if (i32.and (f32.eq (local.get $target) (f32.const 10))
                         (f32.gt (global.get $age) (f32.const 1)))
                (then unreachable))))"#,
    )?;
    let declared = DeclaredProperties::new(
        Arc::from([Field {
            name: "beacon".into(),
            rule: Rule::Entity,
        }]),
        vec![Value::Entity(Some("local-beacon".into()))],
    )
    .map_err(anyhow::Error::msg)?;
    let recipe =
        SpawnedWasmRecipe::new(Arc::new(EntityWasmModule::compile(&bytes)?), Some(declared))?;
    let mut runtime = Runtime::default();
    let mut spawn = |x| {
        runtime.spawn(
            None,
            crate::LocalTransform {
                translation: Vec3::X * x,
                ..Default::default()
            },
            None,
            None,
        )
    };
    let authored = spawn(0.0)?;
    let (a, a_target, b, b_target, replacement) = (
        spawn(0.0)?,
        spawn(10.0)?,
        spawn(0.0)?,
        spawn(20.0)?,
        spawn(0.0)?,
    );
    runtime.prepare_spawned_wasm(&recipe)?;
    runtime.prepare_spawned_wasm(&recipe)?;
    let authored_module = EntityWasmModule::compile(&wat::parse_str(COUNTER)?)?;
    runtime.attach_wasm(authored, &authored_module)?;

    let missing = recipe.stage(a, None, None, |_| None);
    assert!(matches!(missing, Err(error) if error.to_string().contains("local-beacon")));
    assert!(!runtime.has_attached_wasm(a));

    let install = |runtime: &mut Runtime, entity, target| -> Result<()> {
        let mut state = runtime.resources.get_mut::<ScriptState>().unwrap();
        let attachment = recipe.stage(entity, state.catalog.as_ref(), None, |name| {
            (name == "local-beacon").then_some((target, false))
        })?;
        runtime
            .entity_wasm
            .install_spawned(&mut state.wasm, attachment);
        Ok(())
    };
    install(&mut runtime, a, a_target)?;
    runtime.advance_current_pose(TICK)?;
    assert_eq!(runtime.local_translation(a), Some(Vec3::X * 11.0));

    install(&mut runtime, b, b_target)?;
    runtime.advance_current_pose(TICK)?;
    assert_eq!(runtime.local_translation(a), Some(Vec3::X * 11.0));
    assert_eq!(runtime.local_translation(b), Some(Vec3::X * 21.0));
    assert!(runtime.wasm_fault(a).unwrap().contains("unreachable"));

    {
        let mut state = runtime.resources.get_mut::<ScriptState>().unwrap();
        runtime.entity_wasm.remove_spawned(&mut state.wasm, a);
        runtime
            .entity_wasm
            .remove_spawned(&mut state.wasm, authored);
    }
    install(&mut runtime, replacement, a_target)?;
    runtime.advance_current_pose(TICK)?;
    assert!(!runtime.has_attached_wasm(a));
    assert!(runtime.has_attached_wasm(authored));
    assert_eq!(runtime.wasm_faults().count(), 0);
    assert_eq!(runtime.local_translation(authored), Some(Vec3::X * 6.0));
    assert_eq!(runtime.local_translation(b), Some(Vec3::X * 22.0));
    assert_eq!(runtime.local_translation(replacement), Some(Vec3::X * 11.0));
    Ok(())
}
