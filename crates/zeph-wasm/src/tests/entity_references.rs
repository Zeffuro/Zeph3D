use zeph_gameplay::{
    properties::{PropertyKey, PropertyValue as RuntimeValue},
    script_properties::{Field, Instance, Rule, Value},
};

use super::*;

mod native_fields;

const IMPORTS: &str = r#"
    (import "zeph_entity_refs_v1" "resolve" (func $resolve (param i32 i32) (result i32)))
    (import "zeph_entity_refs_v1" "read" (func $read (param i32 i32 i32) (result i32)))
    (import "zeph_entity_refs_v1" "write" (func $write (param i32 i32 i32 i32 i32 i32) (result i32)))"#;
const DATA: &str = r#"
    (memory (export "memory") 1)
    (data (i32.const 0) "door")
    (data (i32.const 8) "alias")
    (data (i32.const 16) "unset")
    (data (i32.const 24) "other")
    (data (i32.const 32) "\ff")
    (global $cached (mut i32) (i32.const 0))
    (func $assert (param i32) (if (i32.eqz (local.get 0)) (then unreachable)))"#;
const RESOLVE: &str = "(call $resolve (i32.const 0) (i32.const 4))";
const TRANSLATE: &str = r#"(call $write (i32.const 1) (i32.const 1) (i32.const 3)
    (i32.reinterpret_f32 (f32.const 4)) (i32.const 0) (i32.const 0))"#;

fn declarations() -> Instance {
    let rows = [
        ("door", Rule::Entity, Value::Entity(Some("entry".into()))),
        ("alias", Rule::Entity, Value::Entity(Some("entry".into()))),
        ("unset", Rule::Entity, Value::Entity(None)),
    ];
    let (fields, values): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .map(|(name, rule, value)| {
            (
                Field {
                    name: name.into(),
                    rule,
                },
                value,
            )
        })
        .unzip();
    Instance::new(fields.into(), values).unwrap()
}

fn instantiate(body: &str) -> Result<Plugin> {
    PluginEngine::new()?
        .compile(&fixture(&format!("{IMPORTS}{DATA}"), body))?
        .instantiate_with_declared_properties(Capabilities::default(), Some(declarations()))
}

fn snapshot(guest: &mut Plugin, translation: [f32; 3], movable: bool) {
    let original = EntityProperties {
        translation,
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
    };
    guest.with_entity_references(|frame| frame.snapshot(0, Some(original), movable));
}

#[test]
fn wasm_entity_references_cache_a_granted_slot_across_updates() -> Result<()> {
    let mut guest = instantiate(&format!(
        r#"
        (if (i64.eq (local.get 0) (i64.const 1)) (then
            (global.set $cached {RESOLVE})
            (call $assert (i32.eq (global.get $cached) (i32.const 1)))
            (call $assert (i32.eq (global.get $cached) (call $resolve (i32.const 8) (i32.const 5))))
            (call $assert (i32.eqz (call $resolve (i32.const 16) (i32.const 5))))
            (call $assert (i32.eqz (call $resolve (i32.const 24) (i32.const 5))))
            (call $assert {TRANSLATE})
            (call $assert (call $write (global.get $cached) (i32.const 5) (i32.const 2)
                (i32.reinterpret_f32 (f32.const 3)) (i32.const 0) (i32.const 0)))
            (call $assert (i32.eqz (call $write (global.get $cached) (i32.const 4) (i32.const 1)
                (i32.const 2) (i32.const 0) (i32.const 0))))
            (call $assert (i32.eqz (call $write (i32.const -1) (i32.const 4) (i32.const 1)
                (i32.const 1) (i32.const 0) (i32.const 0))))
            (call $assert (i32.eqz (call $read (i32.const 1) (i32.const 99) (i32.const -1))))))
        (call $assert (i32.eq (i32.const 3) (call $read (global.get $cached) (i32.const 1) (i32.const 64))))
        (if (i64.eq (local.get 0) (i64.const 1))
            (then (call $assert (f32.eq (f32.load (i32.const 64)) (f32.const 4))))
            (else (call $assert (f32.eq (f32.load (i32.const 64)) (f32.const 8)))
                  (call $assert (i32.eqz {TRANSLATE}))))"#
    ))?;
    assert!(guest.uses_entity_references());
    assert!(!guest.uses_native_component_fields());
    assert!(!guest.uses_entity_properties());
    snapshot(&mut guest, [0.0; 3], true);
    guest.step(1, &[])?;
    guest.with_entity_references(|frame| {
        assert_eq!(frame.target_ids(), ["entry"]);
        assert_eq!(frame.changes().count(), 1);
        assert_eq!(
            frame.get(0, PropertyKey::OutlineWidth),
            Some(RuntimeValue::Number(3.0))
        );
    });
    guest.finish_declared_properties(false);
    guest.with_entity_references(|frame| {
        assert_eq!(frame.slot("door"), Some(0));
        assert_eq!(frame.changes().count(), 0);
        assert_eq!(
            frame.get(0, PropertyKey::Translation),
            Some(RuntimeValue::Vector3([0.0; 3]))
        );
    });
    snapshot(&mut guest, [8.0, 0.0, 0.0], false);
    guest.step(2, &[])?;
    guest.with_entity_references(|frame| assert_eq!(frame.changes().count(), 0));
    Ok(())
}

#[test]
fn wasm_entity_references_discard_changes_on_invalid_guest_memory() -> Result<()> {
    for (body, message) in [
        (
            "(drop (call $resolve (i32.const 32) (i32.const 1)))",
            "field is not UTF-8",
        ),
        (
            "(drop (call $resolve (i32.const -1) (i32.const 1)))",
            "field is out of bounds",
        ),
        (
            "(drop (call $read (i32.const 1) (i32.const 1) (i32.const 65525)))",
            "output is out of bounds",
        ),
    ] {
        let mut guest = instantiate(&format!("(call $assert {TRANSLATE}) {body}"))?;
        snapshot(&mut guest, [0.0; 3], true);
        let error = guest.step(1, &[]).unwrap_err();
        assert!(error.to_string().contains(message), "{error:#}");
        guest.with_entity_references(|frame| {
            assert_eq!(frame.slot("door"), Some(0));
            assert_eq!(frame.changes().count(), 0);
            assert_eq!(
                frame.get(0, PropertyKey::Translation),
                Some(RuntimeValue::Vector3([0.0; 3]))
            );
        });
        assert!(guest.step(2, &[]).is_err());
    }
    Ok(())
}

#[test]
fn wasm_entity_references_are_update_only_and_opt_in() -> Result<()> {
    for body in [
        RESOLVE,
        TRANSLATE,
        "(call $read (i32.const 0) (i32.const 0) (i32.const 0))",
    ] {
        let start = binary(&format!(
            r#"(module {IMPORTS}{DATA}
                (func $start (drop {body}))
                (start $start)
                (func (export "abi_version") (result i32) i32.const 1)
                (func (export "update") (param i64)))"#
        ));
        let Err(error) = Plugin::new(&start, Capabilities::default()) else {
            panic!("start accessed entity references");
        };
        assert!(error.to_string().contains("available only during update"));
    }
    let bytes = fixture("", "");
    let mut guest = PluginEngine::new()?
        .compile(&bytes)?
        .instantiate_with_declared_properties(Capabilities::default(), Some(declarations()))?;
    assert!(!guest.uses_entity_references());
    assert!(!guest.uses_native_component_fields());
    guest.with_entity_references(|frame| assert!(frame.target_ids().is_empty()));
    guest.step(1, &[])?;
    let bytes = fixture(
        &format!("{IMPORTS}{DATA}"),
        &format!(
            r#"(call $assert (i32.eqz {RESOLVE}))
                (call $assert (i32.eqz (call $resolve (i32.const -1) (i32.const 65))))"#
        ),
    );
    let mut unbound = Plugin::new(&bytes, Capabilities::default())?;
    unbound.step(1, &[])?;
    Ok(())
}
