use std::time::Duration;

use glam::Vec2;
use zeph_gameplay::{GameplayNumber, GameplayValue};

use crate::{
    LocalTransform,
    physics::{BodyDesc2d, PhysicsWorld2d, STEP_SECONDS},
};

use super::*;

mod runtime_properties;
mod spawned;

const TICK: Duration = Duration::from_nanos(16_666_667);

#[test]
fn entity_wasm_outline_updates_are_scoped_validated_and_transactional() -> Result<()> {
    use zeph_gameplay::OutlineStyle;

    let module = EntityWasmModule::compile(&wat::parse_str(
        r#"(module
        (import "zeph_outline_v1" "read" (func $read (param i32) (result i32)))
        (import "zeph_outline_v1" "write" (func $write (param i32 f32 f32 f32 f32) (result i32)))
        (memory (export "memory") 1)
        (func (export "abi_version") (result i32) i32.const 1)
        (func $assert (param i32)
            (if (i32.eqz (local.get 0)) (then unreachable)))
        (func (export "update") (param $tick i64)
            (if (i32.eqz (call $read (i32.const 1))) (then
                (call $assert (i32.eqz (call $write (i32.const 7)
                    (f32.const 3) (f32.const 1) (f32.const 0.5) (f32.const 0))))
                (return)))
            (if (i64.eq (local.get $tick) (i64.const 1)) (then
                (call $assert (i32.eq (i32.load (i32.const 1)) (i32.const 0)))
                (call $assert (f32.eq (f32.load (i32.const 5)) (f32.const 2)))
                (call $assert (call $write (i32.const 7)
                    (f32.const 3) (f32.const 1) (f32.const 0.5) (f32.const 0)))
                (call $assert (i32.eqz (call $write (i32.const 0)
                    (f32.const 9) (f32.const 0) (f32.const 0) (f32.const 0))))
                (call $assert (i32.eqz (call $write (i32.const 0)
                    (f32.const 1) (f32.const 0) (f32.const nan) (f32.const 0))))
                (call $assert (call $read (i32.const 1)))
            ))
            (call $assert (i32.eq (i32.load (i32.const 1)) (i32.const 7)))
            (call $assert (f32.eq (f32.load (i32.const 5)) (f32.const 3)))
            (call $assert (f32.eq (f32.load (i32.const 9)) (f32.const 1)))
            (call $assert (f32.eq (f32.load (i32.const 13)) (f32.const 0.5)))
            (call $assert (f32.eq (f32.load (i32.const 17)) (f32.const 0)))
            (if (i64.eq (local.get $tick) (i64.const 2)) (then
                (call $assert (call $write (i32.const 0)
                    (f32.const 8) (f32.const 0) (f32.const 0) (f32.const 1)))
                unreachable))))"#,
    )?)?;
    let original = OutlineStyle {
        enabled: false,
        width: 2.0,
        color: [0.0, 0.25, 1.0],
        pixelated: false,
        on_hover: false,
    };
    let expected = OutlineStyle {
        enabled: true,
        width: 3.0,
        color: [1.0, 0.5, 0.0],
        pixelated: true,
        on_hover: true,
    };
    let mut runtime = Runtime::default();
    let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let other = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let missing = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.bind_script_outline(entity, original)?;
    runtime.bind_script_outline(other, original)?;
    runtime.attach_wasm(entity, &module)?;
    runtime.attach_wasm(missing, &module)?;
    let mut changes = Vec::new();
    runtime.advance_current_pose(TICK)?;
    runtime.drain_script_outline_changes(|id, style| changes.push((id, style)));
    assert_eq!(changes, [(entity, expected)]);
    assert_eq!(runtime.wasm_fault(entity), None);
    assert_eq!(runtime.wasm_fault(missing), None);

    runtime.advance_current_pose(TICK)?;
    assert!(
        runtime
            .wasm_fault(entity)
            .unwrap_or_default()
            .contains("unreachable")
    );
    assert_eq!(runtime.wasm_fault(missing), None);
    runtime.drain_script_outline_changes(|id, style| changes.push((id, style)));
    assert_eq!(changes, [(entity, expected)]);
    let state = runtime
        .resources
        .get::<ScriptState>()
        .expect("script state");
    assert_eq!(state.outlines.get(entity), Some(expected));
    assert_eq!(state.outlines.get(other), Some(original));
    assert_eq!(state.outlines.get(missing), None);
    Ok(())
}

#[test]
fn wasm_action_edges_are_shared_across_script_languages_and_ticks() -> Result<()> {
    let module = EntityWasmModule::compile(&wat::parse_str(
        r#"(module
        (import "zeph_input_v1" "action_state" (func $action (param i32 i32 i32) (result i32)))
        (import "zeph_v1" "position" (func $position (param i32 i32) (result f32)))
        (import "zeph_v1" "move_actor" (func $move (param i32 f32 f32 f32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "signal_beacon")
        (func (export "abi_version") (result i32) i32.const 1)
        (func (export "update") (param i64)
            (if (call $action (i32.const 1) (i32.const 0) (i32.const 13)) (then unreachable))
            (call $move (i32.const 1)
                (f32.add (call $position (i32.const 1) (i32.const 0))
                         (f32.convert_i32_u (call $action (i32.const 2) (i32.const 0) (i32.const 13))))
                (f32.const 0) (f32.const 0))))"#,
    )?)?;
    let frame = |held: bool, pressed: bool, released: bool| {
        let action = |present: bool| present.then(|| serde_json::json!({"named": "signal_beacon"}));
        let actions = |present| action(present).into_iter().collect::<Vec<_>>();
        let state = serde_json::json!({"held": actions(held), "pressed": actions(pressed), "released": actions(released)});
        let empty = serde_json::json!({"held": [], "pressed": [], "released": []});
        serde_json::from_value(serde_json::json!({
            "context": "gameplay", "players": [empty, state, empty, empty],
        }))
    };
    for wasm_first in [false, true] {
        let mut runtime = Runtime::default();
        let wasm = runtime.spawn(None, LocalTransform::default(), None, None)?;
        if wasm_first {
            runtime.attach_wasm(wasm, &module)?;
        }
        #[cfg(feature = "luau")]
        let luau = {
            let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
            runtime.attach_luau(entity, "action observer", r#"
                return function(_, actors, _, _, gameplay)
                    local state = gameplay and gameplay.actions[2].signal_beacon
                    local bits = if state then (if state.held then 1 else 0)
                        + (if state.pressed then 2 else 0) + (if state.released then 4 else 0) else 0
                    local actor = actors[1]
                    return {{actor.id, actor[2] + bits, 0, 0}}
                end
            "#, 1.0)?;
            entity
        };
        if !wasm_first {
            runtime.attach_wasm(wasm, &module)?;
        }
        assert!(runtime.has_wasm_action_input());
        for (tick, input, x) in [
            (2, Some(frame(true, true, false)?), 4.0),
            (4, Some(frame(false, false, true)?), 8.0),
            (6, Some(frame(false, true, true)?), 14.0),
            (8, None, 14.0),
        ] {
            runtime.set_script_input(input);
            assert_eq!(
                runtime.advance_current_pose(Duration::ZERO)?.time.tick,
                tick - 2
            );
            assert_eq!(runtime.advance_current_pose(TICK * 2)?.time.tick, tick);
            assert_eq!(runtime.wasm_fault(wasm), None);
            assert_eq!(runtime.local_translation(wasm), Some(Vec3::X * x));
            #[cfg(feature = "luau")]
            {
                assert_eq!(runtime.luau_fault(luau), None);
                assert_eq!(runtime.local_translation(luau), Some(Vec3::X * x));
            }
        }
    }
    Ok(())
}

#[test]
fn entity_wasm_gameplay_reads_writes_and_discards_a_faulted_update() -> Result<()> {
    let template = r#"(module
        (import "zeph_gameplay_v1" "read_integer" (func $integer (param i32 i32) (result i64)))
        (import "zeph_gameplay_v1" "read_number" (func $number (param i32 i32) (result f64)))
        (import "zeph_gameplay_v1" "read_toggle" (func $toggle (param i32 i32) (result i32)))
        (import "zeph_gameplay_v1" "read_text" (func $text (param i32 i32 i32 i32) (result i32)))
        (import "zeph_gameplay_v1" "write_integer" (func $write_integer (param i32 i32 i32)))
        (import "zeph_gameplay_v1" "write_number" (func $write_number (param i32 i32 f64)))
        (import "zeph_gameplay_v1" "write_toggle" (func $write_toggle (param i32 i32 i32)))
        (import "zeph_gameplay_v1" "write_text" (func $write_text (param i32 i32 i32 i32)))
        (import "zeph_v1" "move_actor" (func $move (param i32 f32 f32 f32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "count")
        (data (i32.const 10) "enabled")
        (data (i32.const 20) "caption")
        (data (i32.const 30) "Ready")
        (data (i32.const 40) "rate")
        (data (i32.const 45) "game/count")
        (func (export "abi_version") (result i32) i32.const 1)
        (func (export "update") (param i64)
            (if (i64.ne (call $integer (i32.const 0) (i32.const 5)) (i64.const -2147483648))
                (then unreachable))
            (if (i64.ne (call $integer (i32.const 10) (i32.const 7)) (i64.const -9223372036854775808))
                (then unreachable))
            (call $write_integer (i32.const 0) (i32.const 5) (i32.const 17))
            (if (i64.ne (call $integer (i32.const 45) (i32.const 10)) (i64.const 10))
                (then unreachable))
            (call $write_integer (i32.const 45) (i32.const 10) (i32.const 11))
            (if (f64.ne (call $number (i32.const 40) (i32.const 4)) (f64.const 2)) (then unreachable))
            (call $write_number (i32.const 40) (i32.const 4) (f64.const 2.5))
            (if (f64.ne (call $number (i32.const 40) (i32.const 4)) (f64.const 2.5)) (then unreachable))
            (if (f64.eq (call $number (i32.const 0) (i32.const 5)) (f64.const 17)) (then unreachable))
            (call $write_toggle (i32.const 10) (i32.const 7) (i32.const 1))
            (call $write_text (i32.const 20) (i32.const 7) (i32.const 30) (i32.const 5))
            (if (i32.ne (call $toggle (i32.const 10) (i32.const 7)) (i32.const 1)) (then unreachable))
            (if (i32.ne (call $text (i32.const 20) (i32.const 7) (i32.const 64) (i32.const 4))
                       (i32.const 5)) (then unreachable))
            (if (i32.load8_u (i32.const 64)) (then unreachable))
            (drop (call $text (i32.const 20) (i32.const 7) (i32.const 64) (i32.const 5)))
            (if (i32.ne (i32.load8_u (i32.const 68)) (i32.const 121)) (then unreachable))
            (call $move (i32.const 1) (f32.const 5) (f32.const 0) (f32.const 0))
            EXTRA
        ))"#;
    for (extra, fault) in [
        ("", None),
        (
            "(call $write_integer (i32.const 10) (i32.const 7) (i32.const 9))",
            Some("expects Toggle"),
        ),
        (
            "(call $write_number (i32.const 40) (i32.const 4) (f64.const nan))",
            Some("number must be finite"),
        ),
        (
            "(drop (call $text (i32.const 20) (i32.const 7) (i32.const 65535) (i32.const 5)))",
            Some("text output is out of bounds"),
        ),
    ] {
        let bytes = wat::parse_str(template.replace("EXTRA", extra))?;
        let module = EntityWasmModule::compile(&bytes)?;
        let mut runtime = Runtime::default();
        let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
        let initial = BTreeMap::from([
            ("count".into(), GameplayValue::Integer(i32::MIN)),
            ("enabled".into(), GameplayValue::Toggle(false)),
            ("caption".into(), GameplayValue::Text("Waiting".into())),
            ("rate".into(), GameplayValue::Number(GameplayNumber::TWO)),
        ]);
        runtime.set_scoped_gameplay_values(
            initial,
            &BTreeMap::from([("count".into(), GameplayValue::Integer(10))]),
        )?;
        let initial_values = runtime.gameplay_values().unwrap().clone();
        runtime.attach_wasm(entity, &module)?;
        runtime.advance_current_pose(TICK)?;
        if let Some(expected) = fault {
            assert!(runtime.wasm_fault(entity).unwrap().contains(expected));
            assert_eq!(runtime.local_translation(entity), Some(Vec3::ZERO));
            assert_eq!(&*runtime.gameplay_values().unwrap(), &initial_values);
        } else {
            assert!(runtime.wasm_fault(entity).is_none());
            assert_eq!(runtime.local_translation(entity), Some(Vec3::X * 5.0));
            assert_eq!(runtime.gameplay_integer("count"), Some(17));
            assert_eq!(runtime.gameplay_integer("game/count"), Some(11));
            assert_eq!(runtime.gameplay_value("rate").unwrap().number(), Some(2.5));
            assert_eq!(
                runtime.gameplay_value("enabled"),
                Some(GameplayValue::Toggle(true))
            );
            assert_eq!(
                runtime.gameplay_value("caption"),
                Some(GameplayValue::Text("Ready".into()))
            );
        }
    }
    Ok(())
}
const COUNTER: &str = r#"(module
    (import "zeph_v1" "actor_count" (func $count (result i32)))
    (import "zeph_v1" "actor_at" (func $actor (param i32) (result i32)))
    (import "zeph_v1" "position" (func $pos (param i32 i32) (result f32)))
    (import "zeph_v1" "move_actor" (func $move (param i32 f32 f32 f32)))
    (global $n (mut f32) (f32.const 0))
    (func (export "abi_version") (result i32) i32.const 1)
    (func (export "update") (param i64)
        (if (i32.ne (call $count) (i32.const 1)) (then unreachable))
        (if (i32.ne (call $actor (i32.const 0)) (i32.const 1)) (then unreachable))
        (global.set $n (f32.add (global.get $n) (f32.const 1)))
        (call $move (i32.const 1)
            (f32.add (call $pos (i32.const 1) (i32.const 0)) (global.get $n))
            (call $pos (i32.const 1) (i32.const 1))
            (f32.const 0))
        (if (f32.gt (call $pos (i32.const 1) (i32.const 1)) (f32.const 0))
            (then
                (call $move (i32.const 2) (f32.const 0) (f32.const 0) (f32.const 0))))))
"#;

#[test]
fn entity_wasm_instances_are_isolated_and_faults_discard_pending_moves() -> Result<()> {
    let bytes = wat::parse_str(COUNTER)?;
    validate_entity_wasm(&bytes)?;
    let module = EntityWasmModule::compile(&bytes)?;
    let mut runtime = Runtime::default();
    let spawn = |runtime: &mut Runtime, x, y| {
        runtime.spawn(
            None,
            LocalTransform {
                translation: Vec3::new(x, y, 0.0),
                ..Default::default()
            },
            None,
            None,
        )
    };
    let first = spawn(&mut runtime, 0.0, 0.0)?;
    let second = spawn(&mut runtime, 10.0, 0.0)?;
    let faulty = spawn(&mut runtime, 20.0, 1.0)?;
    for entity in [first, second, faulty] {
        runtime.attach_wasm(entity, &module)?;
    }

    for delta in [1.0, 3.0, 6.0] {
        assert_eq!(runtime.advance_current_pose(TICK)?.fixed_steps, 1);
        assert_eq!(runtime.local_translation(first), Some(Vec3::X * delta));
        assert_eq!(
            runtime.local_translation(second),
            Some(Vec3::X * (10.0 + delta))
        );
        assert_eq!(
            runtime.local_translation(faulty),
            Some(Vec3::new(20.0, 1.0, 0.0))
        );
        assert!(
            runtime
                .wasm_fault(faulty)
                .unwrap()
                .contains("unknown Wasm actor 2")
        );
        assert_eq!(
            runtime.wasm_faults().map(|(id, _)| id).collect::<Vec<_>>(),
            [faulty]
        );
    }
    Ok(())
}

#[test]
fn entity_wasm_rejects_bad_abi_and_conflicting_drivers() -> Result<()> {
    let invalid = wat::parse_str(COUNTER.replace(
        r#""abi_version") (result i32) i32.const 1"#,
        r#""abi_version") (result i32) i32.const 2"#,
    ))?;
    let error = validate_entity_wasm(&invalid).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unsupported Wasm plugin ABI version 2")
    );
    let invalid = EntityWasmModule::compile(&invalid)?;
    let valid = EntityWasmModule::compile(&wat::parse_str(COUNTER)?)?;
    for attach_first in [false, true] {
        let mut runtime = Runtime::default();
        let entity = runtime.spawn(None, LocalTransform::default(), None, None)?;
        assert!(runtime.attach_wasm(entity, &invalid).is_err());
        assert!(!runtime.has_attached_wasm(entity));
        let mut physics = PhysicsWorld2d::new(Vec2::ZERO, STEP_SECONDS)?;
        let body = physics.insert_body(BodyDesc2d::default())?;
        if attach_first {
            runtime.attach_wasm(entity, &valid)?;
            assert!(runtime.attach_wasm(entity, &valid).is_err());
            assert!(
                runtime
                    .bind_physics_2d(physics, vec![(entity, body)])
                    .is_err()
            );
        } else {
            runtime.bind_physics_2d(physics, vec![(entity, body)])?;
            assert!(runtime.attach_wasm(entity, &valid).is_err());
        }
        assert_eq!(runtime.has_attached_wasm(entity), attach_first);
        runtime.advance_current_pose(TICK)?;
        let late = runtime.spawn(None, LocalTransform::default(), None, None)?;
        let error = runtime.attach_wasm(late, &valid).unwrap_err();
        assert!(error.to_string().contains("before the first fixed update"));
    }
    Ok(())
}

#[test]
fn entity_wasm_reads_typed_properties_from_its_own_store() -> Result<()> {
    let bytes = wat::parse_str(
        r#"(module
            (import "zeph_properties_v1" "property_f32" (func $number (param i32 i32) (result f32)))
            (import "zeph_properties_v1" "property_bool" (func $bool (param i32 i32) (result i32)))
            (import "zeph_properties_v1" "property_i32" (func $int (param i32 i32) (result i32)))
            (import "zeph_properties_v1" "property_vec3" (func $vector (param i32 i32 i32) (result f32)))
            (import "zeph_properties_v1" "property_string" (func $string (param i32 i32 i32 i32) (result i32)))
            (import "zeph_v1" "move_actor" (func $move (param i32 f32 f32 f32)))
            (memory (export "memory") 1)
            (data (i32.const 0) "rateflagcounttextoffset")
            (func (export "abi_version") (result i32) i32.const 1)
            (func (export "update") (param i64)
                (if (i32.ne (call $int (i32.const 8) (i32.const 5)) (i32.const 16777217))
                    (then unreachable))
                (if (i32.ne (call $string (i32.const 13) (i32.const 4) (i32.const 0) (i32.const 0)) (i32.const 5))
                    (then unreachable))
                (drop (call $string (i32.const 13) (i32.const 4) (i32.const 64) (i32.const 5)))
                (if (i32.ne (i32.load8_u (i32.const 68)) (i32.const 169))
                    (then unreachable))
                (call $move (i32.const 1)
                    (call $number (i32.const 0) (i32.const 4))
                    (f32.convert_i32_s (call $bool (i32.const 4) (i32.const 4)))
                    (call $vector (i32.const 17) (i32.const 6) (i32.const 2)))))"#,
    )?;
    let module = EntityWasmModule::compile(&bytes)?;
    let mut runtime = Runtime::default();
    let values = |rate, flag, z| {
        BTreeMap::from([
            ("rate".into(), PropertyValue::Number(rate)),
            ("flag".into(), PropertyValue::Bool(flag)),
            ("count".into(), PropertyValue::Integer(16_777_217)),
            ("text".into(), PropertyValue::String("café".into())),
            ("offset".into(), PropertyValue::Vector3([1.0, 0.0, z])),
        ])
    };
    let first = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let second = runtime.spawn(None, LocalTransform::default(), None, None)?;
    let wrong = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.attach_wasm_with_properties(first, &module, Some(values(2.5, true, -3.0)))?;
    runtime.attach_wasm_with_properties(second, &module, Some(values(-5.0, false, 4.0)))?;
    let mut wrong_values = values(1.0, true, 0.0);
    wrong_values.insert("text".into(), PropertyValue::Integer(5));
    runtime.attach_wasm_with_properties(wrong, &module, Some(wrong_values))?;
    runtime.advance_current_pose(TICK)?;
    assert_eq!(
        runtime.local_translation(first),
        Some(Vec3::new(2.5, 1.0, -3.0))
    );
    assert_eq!(
        runtime.local_translation(second),
        Some(Vec3::new(-5.0, 0.0, 4.0))
    );
    assert_eq!(runtime.local_translation(wrong), Some(Vec3::ZERO));
    assert!(
        runtime
            .wasm_fault(wrong)
            .unwrap()
            .contains("expected a string Wasm property")
    );
    Ok(())
}
