use zeph_gameplay::properties::{PropertyKey, PropertyValue as RuntimeValue};

use super::*;

mod declared;

const IMPORTS: &str = r#"
    (import "zeph_entity_properties_v1" "read" (func $read (param i32 i32 i32 i32 i32) (result i32)))
    (import "zeph_entity_properties_v1" "write" (func $write (param i32 i32 i32 i32 i32 i32 i32 i32) (result i32)))"#;
const MEMORY: &str = r#"
    (memory (export "memory") 1)
    (data (i32.const 0) "zeph/transform")
    (data (i32.const 16) "translation")
    (data (i32.const 32) "zeph/outline")
    (data (i32.const 48) "width")
    (data (i32.const 56) "enabled")
    (data (i32.const 64) "\ff")
    (func $assert (param i32) (if (i32.eqz (local.get 0)) (then unreachable)))"#;
const LEGACY_OUTLINE: &str = r#"
    (import "zeph_outline_v1" "write" (func $outline (param i32 f32 f32 f32 f32) (result i32)))"#;
const TRANSLATE: &str = r#"(call $write
    (i32.const 0) (i32.const 14) (i32.const 16) (i32.const 11)
    (i32.const 3) (i32.reinterpret_f32 (f32.const 4)) (i32.const 0) (i32.const 0))"#;
const WIDTH: &str = r#"(call $write
    (i32.const 32) (i32.const 12) (i32.const 48) (i32.const 5)
    (i32.const 2) (i32.reinterpret_f32 (f32.const 4)) (i32.const 0) (i32.const 0))"#;

fn properties() -> EntityProperties {
    EntityProperties {
        translation: ACTORS[0].position,
        rotation: Default::default(),
        scale: [1.0; 3],
        rotation_driven: false,
        outline: Some(OutlineStyle {
            enabled: false,
            width: 2.0,
            color: [0.0, 0.5, 1.0],
            pixelated: false,
            on_hover: false,
        }),
    }
}

#[test]
fn wasm_runtime_properties_read_and_stage_all_value_kinds() -> Result<()> {
    let bytes = fixture(
        &format!("{IMPORTS}{MEMORY}"),
        &format!(
            r#"
        (call $assert (i32.eq (i32.const 3)
            (call $read (i32.const 0) (i32.const 14) (i32.const 16) (i32.const 11) (i32.const 90))))
        (call $assert (f32.eq (f32.const 2) (f32.load (i32.const 94))))
        (call $assert {TRANSLATE})
        (call $assert {WIDTH})
        (call $assert (i32.eq (i32.const 2)
            (call $read (i32.const 32) (i32.const 12) (i32.const 48) (i32.const 5) (i32.const 90))))
        (call $assert (f32.eq (f32.const 4) (f32.load (i32.const 90))))
        (call $assert (call $write (i32.const 32) (i32.const 12) (i32.const 56) (i32.const 7)
            (i32.const 1) (i32.const 1) (i32.const 0) (i32.const 0)))
        (call $assert (i32.eq (i32.const 1)
            (call $read (i32.const 32) (i32.const 12) (i32.const 56) (i32.const 7) (i32.const 90))))
        (call $assert (i32.eq (i32.const 1) (i32.load (i32.const 90))))
        (call $assert (i32.eqz
            (call $read (i32.const 0) (i32.const 14) (i32.const 56) (i32.const 7) (i32.const -1))))
        (call $assert (i32.eqz (call $write (i32.const 32) (i32.const 12) (i32.const 48) (i32.const 5)
            (i32.const 2) (i32.reinterpret_f32 (f32.const nan)) (i32.const 0) (i32.const 0))))
        (call $assert (i32.eqz (call $write (i32.const 32) (i32.const 12) (i32.const 56) (i32.const 7)
            (i32.const 2) (i32.const 0) (i32.const 0) (i32.const 0))))"#
        ),
    );
    let mut guest = Plugin::new(&bytes, Capabilities::default())?;
    assert!(guest.uses_entity_properties());
    let mut current = properties();
    guest.step_with_scene(
        1,
        &ACTORS[..1],
        SceneStep {
            entity_properties: Some(&mut current),
            ..Default::default()
        },
    )?;
    assert_eq!(current.translation, [4.0, 0.0, 0.0]);
    assert_eq!(
        current.get(PropertyKey::OutlineWidth),
        Some(RuntimeValue::Number(4.0))
    );
    assert_eq!(
        current.get(PropertyKey::OutlineEnabled),
        Some(RuntimeValue::Bool(true))
    );
    Ok(())
}

#[test]
fn wasm_runtime_properties_reject_traps_and_conflicting_legacy_writes() -> Result<()> {
    let legacy_outline = "(drop (call $outline (i32.const 1) (f32.const 3) (f32.const 0) (f32.const 0) (f32.const 0)))";
    for (body, message) in [
        (
            format!(
                "(drop {TRANSLATE}) (drop (call $read (i32.const 0) (i32.const 14) (i32.const 16) (i32.const 11) (i32.const 65525)))"
            ),
            "output is out of bounds",
        ),
        (
            format!(
                "(drop {TRANSLATE}) (drop (call $read (i32.const 64) (i32.const 1) (i32.const 16) (i32.const 11) (i32.const 90)))"
            ),
            "not UTF-8",
        ),
        (
            format!(
                "(drop {TRANSLATE}) (drop (call $read (i32.const -1) (i32.const 1) (i32.const 16) (i32.const 11) (i32.const 90)))"
            ),
            "identifier is out of bounds",
        ),
        (format!("(drop {TRANSLATE}) {MOVE_ONE}"), "mixed move_actor"),
        (format!("{MOVE_ONE} (drop {TRANSLATE})"), "mixed move_actor"),
        (
            format!("(drop {WIDTH}) {legacy_outline}"),
            "mixed legacy outline",
        ),
        (
            format!("{legacy_outline} (drop {WIDTH})"),
            "mixed legacy outline",
        ),
    ] {
        let bytes = fixture(
            &format!("{IMPORTS}{LEGACY_OUTLINE}{MOVE_IMPORT}{MEMORY}"),
            &body,
        );
        let mut guest = Plugin::new(&bytes, MOVES)?;
        let original = properties();
        let mut current = original;
        let mut outline = original.outline.unwrap();
        let error = guest
            .step_with_scene(
                1,
                &ACTORS[..1],
                SceneStep {
                    outline: Some(&mut outline),
                    entity_properties: Some(&mut current),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains(message), "{error:#}");
        assert_eq!(current, original);
        assert_eq!(Some(outline), original.outline);
        assert!(guest.step(2, &ACTORS[..1]).is_err());
    }
    Ok(())
}

#[test]
fn wasm_runtime_properties_are_update_only_and_opt_in() -> Result<()> {
    let start = binary(&format!(
        r#"(module {IMPORTS}{MEMORY}
            (func $start (drop {TRANSLATE}))
            (start $start)
            (func (export "abi_version") (result i32) i32.const 1)
            (func (export "update") (param i64)))"#
    ));
    let result = Plugin::new(&start, Capabilities::default());
    let Err(error) = result else {
        panic!("start accessed entity properties");
    };
    assert!(error.to_string().contains("available only during update"));
    let bytes = fixture(
        &format!("{IMPORTS}{MEMORY}"),
        &format!("(call $assert (i32.eqz {TRANSLATE}))"),
    );
    assert!(
        Plugin::new(&bytes, Capabilities::default())?
            .step(1, &[])?
            .is_empty()
    );
    Ok(())
}
