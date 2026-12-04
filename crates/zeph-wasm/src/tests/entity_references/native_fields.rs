use zeph_gameplay::properties::references::{NativeField, NativeKind};

use super::*;

const NATIVE_IMPORTS: &str = r#"
    (import "zeph_entity_refs_v1" "resolve_native" (func $field (param i32 i32 i32 i32 i32) (result i32)))
    (import "zeph_entity_refs_v1" "read_native" (func $read_native (param i32 i32) (result i32)))
    (import "zeph_entity_refs_v1" "write_native" (func $write_native (param i32 i32 i32 i32 i32) (result i32)))"#;
const NATIVE_DATA: &str = r#"
    (data (i32.const 80) "showcase/patrol")
    (data (i32.const 96) "enabled")
    (data (i32.const 104) "speed")
    (data (i32.const 112) "axis")
    (data (i32.const 120) "distance")
    (data (i32.const 136) "missing")
    (global $enabled (mut i32) (i32.const 0))
    (global $other_enabled (mut i32) (i32.const 0))
    (global $speed (mut i32) (i32.const 0))
    (global $axis (mut i32) (i32.const 0))
    (global $distance (mut i32) (i32.const 0))
    (func $lookup (param $handle i32) (param $ptr i32) (param $len i32) (result i32)
        (call $field (local.get $handle) (i32.const 80) (i32.const 15)
            (local.get $ptr) (local.get $len)))
    (func $boolean (param $token i32) (result i32)
        (call $assert (i32.eq (i32.const 1) (call $read_native (local.get $token) (i32.const 256))))
        (i32.load (i32.const 256)))
    (func $set_boolean (param $token i32) (param $value i32) (result i32)
        (call $write_native (local.get $token) (i32.const 1) (local.get $value) (i32.const 0) (i32.const 0)))
    (func $set_number (param $token i32) (param $value f32) (result i32)
        (call $write_native (local.get $token) (i32.const 2) (i32.reinterpret_f32 (local.get $value))
            (i32.const 0) (i32.const 0)))"#;

const ENABLED: NativeField = NativeField {
    component: "showcase/patrol",
    id: "enabled",
    kind: NativeKind::Bool,
    writable: true,
};
const SPEED: NativeField = NativeField {
    id: "speed",
    kind: NativeKind::Number {
        min: 0.0,
        max: 10.0,
    },
    ..ENABLED
};
const AXIS: NativeField = NativeField {
    id: "axis",
    kind: NativeKind::Vector3,
    ..ENABLED
};
const DISTANCE: NativeField = NativeField {
    id: "distance",
    writable: false,
    ..SPEED
};

fn instantiate_native(body: &str) -> Result<Plugin> {
    let rows = [("door", "one"), ("alias", "one"), ("other", "two")];
    let (fields, values): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .map(|(name, id)| {
            (
                Field {
                    name: name.into(),
                    rule: Rule::Entity,
                },
                Value::Entity(Some(id.into())),
            )
        })
        .unzip();
    let instance = Instance::new(fields.into(), values).unwrap();
    let mut guest = PluginEngine::new()?
        .compile(&fixture(
            &format!("{IMPORTS}{NATIVE_IMPORTS}{DATA}{NATIVE_DATA}"),
            body,
        ))?
        .instantiate_with_declared_properties(Capabilities::default(), Some(instance))?;
    guest.with_entity_references(|frame| {
        frame.configure_native(0, [ENABLED, SPEED, AXIS, DISTANCE]);
        frame.configure_native(1, [ENABLED]);
    });
    snapshot_native(&mut guest, false, true);
    Ok(guest)
}

fn snapshot_native(guest: &mut Plugin, enabled: bool, other_enabled: bool) {
    snapshot(guest, [0.0; 3], true);
    guest.with_entity_references(|frame| {
        frame.snapshot_native(0, 0, Some(RuntimeValue::Bool(enabled)));
        frame.snapshot_native(0, 1, Some(RuntimeValue::Number(2.0)));
        frame.snapshot_native(0, 2, Some(RuntimeValue::Vector3([1.0, 0.0, 0.0])));
        frame.snapshot_native(0, 3, Some(RuntimeValue::Number(5.0)));
        frame.snapshot_native(1, 0, Some(RuntimeValue::Bool(other_enabled)));
    });
}

#[test]
fn wasm_native_component_fields_keep_target_and_type_across_ticks() -> Result<()> {
    let mut guest = instantiate_native(&format!(
        r#"
        (if (i64.eq (local.get 0) (i64.const 1))
            (then
                (global.set $cached {RESOLVE})
                (global.set $enabled (call $lookup (global.get $cached) (i32.const 96) (i32.const 7)))
                (global.set $other_enabled (call $lookup (call $resolve (i32.const 24) (i32.const 5))
                    (i32.const 96) (i32.const 7)))
                (global.set $speed (call $lookup (global.get $cached) (i32.const 104) (i32.const 5)))
                (global.set $axis (call $lookup (global.get $cached) (i32.const 112) (i32.const 4)))
                (global.set $distance (call $lookup (global.get $cached) (i32.const 120) (i32.const 8)))
                (call $assert (i32.eq (global.get $enabled)
                    (call $lookup (call $resolve (i32.const 8) (i32.const 5)) (i32.const 96) (i32.const 7))))
                (call $assert (i32.ne (global.get $enabled) (global.get $other_enabled)))
                (call $assert (i32.eqz (call $lookup (i32.const 0) (i32.const 96) (i32.const 7))))
                (call $assert (i32.eqz (call $lookup (i32.const 3) (i32.const 96) (i32.const 7))))
                (call $assert (i32.eqz (call $lookup (i32.const 2) (i32.const 104) (i32.const 5))))
                (call $assert (i32.eqz (call $lookup (global.get $cached) (i32.const 136) (i32.const 7))))
                (call $assert (i32.eqz (call $field (global.get $cached)
                    (i32.const -1) (i32.const 97) (i32.const 96) (i32.const 7))))
                (call $assert (i32.eqz (call $read_native (i32.const -1) (i32.const -1))))
                (call $assert (i32.eqz (call $set_boolean (i32.const 99) (i32.const 1))))
                (call $assert (i32.eqz (call $boolean (global.get $enabled))))
                (call $assert (call $boolean (global.get $other_enabled)))
                (call $assert (call $set_boolean (global.get $enabled) (i32.const 1)))
                (call $assert (call $set_boolean (global.get $other_enabled) (i32.const 0)))
                (call $assert (call $set_number (global.get $speed) (f32.const 4)))
                (call $assert (i32.eqz (call $set_number (global.get $speed) (f32.const nan))))
                (call $assert (i32.eqz (call $set_number (global.get $speed) (f32.const 11))))
                (call $assert (i32.eqz (call $set_number (global.get $enabled) (f32.const 1))))
                (call $assert (i32.eqz (call $set_boolean (global.get $axis) (i32.const 1))))
                (call $assert (i32.eqz (call $set_boolean (global.get $enabled) (i32.const 2))))
                (call $assert (i32.eqz (call $set_number (global.get $distance) (f32.const 9))))
                (call $assert (call $write_native (global.get $axis) (i32.const 3)
                    (i32.const 0) (i32.reinterpret_f32 (f32.const 1)) (i32.const 0)))
                (call $assert (i32.eq (i32.const 3) (call $read_native (global.get $axis) (i32.const 256))))
                (call $assert (f32.eq (f32.load (i32.const 260)) (f32.const 1)))
                (call $assert (i32.eq (i32.const 2) (call $read_native (global.get $distance) (i32.const 256))))
                (call $assert (f32.eq (f32.load (i32.const 256)) (f32.const 5)))
                (call $assert {TRANSLATE}))
            (else
                (call $assert (call $boolean (global.get $enabled)))
                (call $assert (i32.eqz (call $boolean (global.get $other_enabled))))
                (call $assert (call $set_boolean (global.get $enabled) (i32.const 0)))
                (call $assert (i32.eqz (call $read_native (global.get $distance) (i32.const -1))))
                (call $assert (i32.eqz (call $set_number (global.get $distance) (f32.const 6))))
                (call $assert (i32.eq (i32.const 3)
                    (call $read (global.get $cached) (i32.const 1) (i32.const 256))))))
        (call $assert (i32.eq (i32.const 2) (call $read_native (global.get $speed) (i32.const 256))))
        (call $assert (f32.eq (f32.load (i32.const 256))
            (if (result f32) (i64.eq (local.get 0) (i64.const 1))
                (then (f32.const 4)) (else (f32.const 2)))))"#
    ))?;
    assert!(guest.uses_entity_references());
    assert!(guest.uses_native_component_fields());
    guest.step(1, &[])?;
    guest.with_entity_references(|frame| {
        assert_eq!(frame.target_ids(), ["one", "two"]);
        assert_eq!(frame.native_get(0, 0), Some(RuntimeValue::Bool(true)));
        assert_eq!(frame.native_get(0, 1), Some(RuntimeValue::Number(4.0)));
        assert_eq!(
            frame.native_get(0, 2),
            Some(RuntimeValue::Vector3([0.0, 1.0, 0.0]))
        );
        assert_eq!(frame.native_get(1, 0), Some(RuntimeValue::Bool(false)));
        assert_eq!(
            frame.get(0, PropertyKey::Translation),
            Some(RuntimeValue::Vector3([4.0, 0.0, 0.0]))
        );
    });
    guest.finish_declared_properties(false);
    guest.with_entity_references(|frame| {
        assert_eq!(frame.native_get(0, 0), Some(RuntimeValue::Bool(false)));
        assert_eq!(frame.native_get(0, 1), Some(RuntimeValue::Number(2.0)));
        assert_eq!(frame.native_get(1, 0), Some(RuntimeValue::Bool(true)));
        assert_eq!(frame.changes().count(), 0);
    });
    snapshot_native(&mut guest, true, false);
    guest.with_entity_references(|frame| frame.snapshot_native(0, 3, None));
    guest.step(2, &[])?;
    guest.with_entity_references(|frame| {
        assert_eq!(frame.native_get(0, 0), Some(RuntimeValue::Bool(false)));
        assert_eq!(frame.native_get(1, 0), Some(RuntimeValue::Bool(false)));
    });
    Ok(())
}

#[test]
fn wasm_native_component_fields_discard_on_invalid_guest_memory() -> Result<()> {
    for (malformed, diagnostic) in [
        (
            "(call $field (i32.const 1) (i32.const -1) (i32.const 1) (i32.const 96) (i32.const 7))",
            "identifier is out of bounds",
        ),
        (
            "(call $field (i32.const 1) (i32.const 80) (i32.const 15) (i32.const 32) (i32.const 1))",
            "identifier is not UTF-8",
        ),
        (
            "(call $read_native (global.get $enabled) (i32.const 65525))",
            "output is out of bounds",
        ),
    ] {
        let mut guest = instantiate_native(&format!(
            r#"(global.set $enabled (call $lookup {RESOLVE} (i32.const 96) (i32.const 7)))
                (call $assert (call $set_boolean (global.get $enabled) (i32.const 1)))
                (call $assert {TRANSLATE})
                (drop {malformed})"#
        ))?;
        let error = guest.step(1, &[]).unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error:#}");
        guest.with_entity_references(|frame| {
            assert_eq!(frame.native_get(0, 0), Some(RuntimeValue::Bool(false)));
            assert_eq!(frame.changes().count(), 0);
        });
        assert!(guest.step(2, &[]).is_err());
    }
    Ok(())
}

#[test]
fn wasm_native_component_fields_are_update_only_without_legacy_imports() -> Result<()> {
    for expression in [
        "(call $field (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0))",
        "(call $read_native (i32.const 0) (i32.const 0))",
        "(call $write_native (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0))",
    ] {
        let bytes = fixture(
            NATIVE_IMPORTS,
            &format!("(if (i32.ne {expression} (i32.const 0)) (then unreachable))"),
        );
        let mut guest = Plugin::new(&bytes, Capabilities::default())?;
        assert!(guest.uses_entity_references());
        assert!(guest.uses_native_component_fields());
        guest.step(1, &[])?;

        let start = binary(&format!(
            r#"(module {NATIVE_IMPORTS}
                (func $start (drop {expression}))
                (start $start)
                (func (export "abi_version") (result i32) i32.const 1)
                (func (export "update") (param i64)))"#
        ));
        let Err(error) = Plugin::new(&start, Capabilities::default()) else {
            panic!("start accessed a native component field");
        };
        assert!(error.to_string().contains("available only during update"));
    }
    Ok(())
}

#[test]
fn wasm_referenced_animation_reads_text_and_stages_typed_inputs() -> Result<()> {
    use zeph_gameplay::properties::{AnimationInputValue, EntityAnimationProperties};

    let text_import = r#"
        (import "zeph_entity_refs_v1" "read_native_text"
            (func $text (param i32 i32 i32) (result i32)))"#;
    let scene = r#"
        (data (i32.const 144) "zeph/animation-state-machine")
        (data (i32.const 176) "state")
        (data (i32.const 184) "armed")
        (global $state (mut i32) (i32.const 0))
        (global $armed (mut i32) (i32.const 0))"#;
    let body = format!(
        r#"
        (if (i64.eq (local.get 0) (i64.const 1))
          (then
            (global.set $state (call $field {RESOLVE}
                (i32.const 144) (i32.const 28) (i32.const 176) (i32.const 5)))
            (global.set $armed (call $field {RESOLVE}
                (i32.const 144) (i32.const 28) (i32.const 184) (i32.const 5)))
            (call $assert (i32.eq (i32.const -1) (call $text (global.get $armed) (i32.const 256) (i32.const 8))))
            (call $assert (i32.eq (i32.const 6) (call $text (global.get $state) (i32.const -1) (i32.const 4))))
            (call $assert (i32.eq (i32.const 6) (call $text (global.get $state) (i32.const 256) (i32.const 6))))
            (call $assert (i32.eq (i32.const 35267) (i32.load16_u (i32.const 256))))
            (call $assert (i32.eqz (call $write_native (global.get $state)
                (i32.const 1) (i32.const 1) (i32.const 0) (i32.const 0))))
            (call $assert (call $write_native (global.get $armed)
                (i32.const 1) (i32.const 1) (i32.const 0) (i32.const 0)))
            (call $assert (i32.eq (i32.const 1) (call $read_native (global.get $armed) (i32.const 256))))
            (call $assert (i32.eq (i32.const 1) (i32.load (i32.const 256)))))
          (else
            (call $assert (i32.eq (i32.const -1) (call $text (global.get $state) (i32.const 256) (i32.const 8))))))"#
    );
    let mut guest = PluginEngine::new()?
        .compile(&fixture(
            &format!("{IMPORTS}{NATIVE_IMPORTS}{text_import}{DATA}{scene}"),
            &body,
        ))?
        .instantiate_with_declared_properties(Capabilities::default(), Some(declarations()))?;
    let properties = EntityAnimationProperties::new(
        "Éveil".into(),
        &[("armed".into(), AnimationInputValue::Toggle(false))].into(),
    );
    snapshot(&mut guest, [0.0; 3], true);
    guest.with_entity_references(|frame| frame.snapshot_animation(0, Some(&properties)));
    guest.step(1, &[])?;
    guest.finish_declared_properties(true);
    guest.with_entity_references(|frame| frame.snapshot_animation(0, None));
    guest.step(2, &[])?;
    Ok(())
}
