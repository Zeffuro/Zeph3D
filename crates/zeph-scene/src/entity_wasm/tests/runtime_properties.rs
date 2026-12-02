use zeph_gameplay::OutlineStyle;

use super::*;
use crate::Spin;

const HEADER: &str = r#"
    (import "zeph_entity_properties_v1" "write"
        (func $write (param i32 i32 i32 i32 i32 i32 i32 i32) (result i32)))
    (import "zeph_v1" "move_actor" (func $move (param i32 f32 f32 f32)))
    (memory (export "memory") 1)
    (data (i32.const 0) "zeph/transform")
    (data (i32.const 16) "scale")
    (data (i32.const 32) "rotation_degrees")
    (data (i32.const 56) "zeph/outline")
    (data (i32.const 72) "width")
    (func $assert (param i32) (if (i32.eqz (local.get 0)) (then unreachable)))
    (func $rotate (result i32)
        (call $write (i32.const 0) (i32.const 14) (i32.const 32) (i32.const 16)
            (i32.const 3) (i32.const 0) (i32.const 0) (i32.reinterpret_f32 (f32.const 90))))
    (func $scale (param f32 f32 f32)
        (call $assert (call $write (i32.const 0) (i32.const 14) (i32.const 16) (i32.const 5)
            (i32.const 3)
            (i32.reinterpret_f32 (local.get 0)) (i32.reinterpret_f32 (local.get 1))
            (i32.reinterpret_f32 (local.get 2)))))
    (func $width (param f32)
        (call $assert (call $write (i32.const 56) (i32.const 12) (i32.const 72) (i32.const 5)
            (i32.const 2) (i32.reinterpret_f32 (local.get 0)) (i32.const 0) (i32.const 0))))
    (func (export "abi_version") (result i32) i32.const 1)"#;

fn module(update_body: &str) -> Result<EntityWasmModule> {
    EntityWasmModule::compile(&wat::parse_str(format!(
        r#"(module {HEADER} (func (export "update") (param $tick i64) {update_body}))"#
    ))?)
}

#[test]
fn entity_wasm_runtime_properties_commit_pose_and_outline_together() -> Result<()> {
    let module = module(
        r#"
        (call $assert (call $rotate))
        (call $scale (f32.const 2) (f32.const 3) (f32.const 4))
        (call $width (f32.const 3))
        (call $move (i32.const 1) (f32.const 2) (f32.const 0) (f32.const 0))
        (if (i64.eq (local.get $tick) (i64.const 2)) (then
            (call $scale (f32.const 5) (f32.const 6) (f32.const 7))
            (call $width (f32.const 6))
            unreachable))"#,
    )?;
    let mut runtime = Runtime::default();
    let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let other = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let outline = OutlineStyle {
        enabled: true,
        width: 2.0,
        color: [0.0, 0.5, 1.0],
        pixelated: false,
        on_hover: false,
    };
    runtime.bind_script_outline(entity, outline)?;
    runtime.bind_script_outline(other, outline)?;
    runtime.attach_wasm(entity, &module)?;
    let mut changes = Vec::new();
    for update in 0..2 {
        runtime.advance_current_pose(TICK)?;
        let pose = runtime.world.get::<Pose>(entity)?;
        assert_eq!(pose.current.translation, Vec3::X * 2.0);
        assert_eq!(pose.current.scale, Vec3::new(2.0, 3.0, 4.0));
        assert!((pose.current.rotation * Vec3::X).abs_diff_eq(Vec3::Y, 1e-5));
        if update == 0 {
            assert_eq!(pose.previous.scale, Vec3::ONE);
            assert!(runtime.wasm_fault(entity).is_none());
        } else {
            assert_eq!(pose.previous.scale, pose.current.scale);
            assert!(
                runtime
                    .wasm_fault(entity)
                    .unwrap_or_default()
                    .contains("unreachable")
            );
        }
        drop(pose);
        runtime.drain_script_outline_changes(|id, style| changes.push((id, style)));
    }
    assert_eq!(
        changes,
        [(
            entity,
            OutlineStyle {
                width: 3.0,
                ..outline
            }
        )]
    );
    let state = runtime.resources.get::<ScriptState>().unwrap();
    assert_eq!(state.outlines.get(other), Some(outline));
    Ok(())
}

#[test]
fn entity_wasm_runtime_properties_leave_spin_in_charge_of_rotation() -> Result<()> {
    let module = module(
        r#"(call $assert (i32.eqz (call $rotate)))
           (call $scale (f32.const 2) (f32.const 2) (f32.const 2))"#,
    )?;
    let mut runtime = Runtime::default();
    let spin = Spin {
        yaw: 0.0,
        pitch: 0.0,
        yaw_rate: 2.0,
        pitch_rate: 1.0,
    };
    let entity = runtime.spawn(None, LocalTransform::default(), Some(spin), None)?;
    runtime.attach_wasm(entity, &module)?;
    for tick in 1..=2 {
        runtime.advance_current_pose(TICK)?;
        assert!(runtime.wasm_fault(entity).is_none());
        let pose = runtime.world.get::<Pose>(entity)?;
        assert_eq!(pose.current.scale, Vec3::splat(2.0));
        assert!(pose.current.rotation.abs_diff_eq(spin.rotation(tick), 1e-6));
        assert!(
            pose.previous
                .rotation
                .abs_diff_eq(spin.rotation(tick - 1), 1e-6)
        );
    }
    Ok(())
}
