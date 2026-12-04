use zeph_gameplay::script_properties::{Field, Instance, Rule, Value, ValueRef};

use super::*;

const INPUT: &str = r#"
    (import "zeph_properties_v1" "property_i32" (func $integer (param i32 i32) (result i32)))
    (import "zeph_properties_v1" "property_string" (func $string (param i32 i32 i32 i32) (result i32)))
    (import "zeph_properties_v1" "property_asset" (func $asset (param i32 i32 i32 i32) (result i32)))
    (import "zeph_properties_v1" "property_prefab" (func $prefab (param i32 i32 i32 i32) (result i32)))
    (memory (export "memory") 1)
    (data (i32.const 0) "zeph/script-properties")
    (data (i32.const 32) "score")
    (data (i32.const 40) "caption")
    (data (i32.const 56) "texture")
    (data (i32.const 72) "cafe\c3\a9")
    (data (i32.const 80) "draft")
    (data (i32.const 96) "absent")
    (data (i32.const 170) "pickup")
    (data (i32.const 184) "optional_pickup")
    (func $assert (param i32) (if (i32.eqz (local.get 0)) (then unreachable)))
    (func $get (param $name i32) (param $len i32) (result i32)
        (call $read (i32.const 0) (i32.const 22) (local.get $name) (local.get $len) (i32.const 112)))
    (func $set (param $name i32) (param $len i32) (param $tag i32) (param $x i32) (param $y i32) (result i32)
        (call $write (i32.const 0) (i32.const 22) (local.get $name) (local.get $len)
            (local.get $tag) (local.get $x) (local.get $y) (i32.const 0)))"#;

fn declared() -> Instance {
    let rows = [
        (
            "score",
            Rule::Integer(Some([16_777_217, 16_777_221])),
            Value::Integer(16_777_217),
        ),
        ("caption", Rule::String, Value::String("draft".into())),
        (
            "texture",
            Rule::Asset,
            Value::Asset(Some("texture/flag".into())),
        ),
        (
            "pickup",
            Rule::Prefab,
            Value::Prefab(Some("health-pickup".into())),
        ),
        ("optional_pickup", Rule::Prefab, Value::Prefab(None)),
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

fn run(guest: &mut Plugin, tick: u64) -> Result<()> {
    let mut entity = properties();
    guest.step_with_scene(
        tick,
        &ACTORS[..1],
        SceneStep {
            entity_properties: Some(&mut entity),
            ..Default::default()
        },
    )?;
    Ok(())
}

#[test]
fn wasm_declared_script_properties_validate_types_and_rollback_after_trap() -> Result<()> {
    let bytes = fixture(
        &format!("{IMPORTS}{INPUT}"),
        r#"
        (if (i64.eq (local.get 0) (i64.const 1)) (then
            (call $assert (i32.eq (i32.const 4) (call $get (i32.const 32) (i32.const 5))))
            (call $assert (i32.eq (i32.const 16777217) (i32.load (i32.const 112))))
            (call $assert (call $set (i32.const 32) (i32.const 5) (i32.const 4) (i32.const 16777219) (i32.const 0)))
            (call $assert (call $set (i32.const 40) (i32.const 7) (i32.const 5) (i32.const 72) (i32.const 6)))))
        (call $assert (i32.eq (i32.const 16777219) (call $integer (i32.const 32) (i32.const 5))))
        (call $assert (i32.eq (i32.const 5) (call $get (i32.const 40) (i32.const 7))))
        (call $assert (i32.eq (i32.const 6) (i32.load (i32.const 112))))
        (call $assert (i32.eq (i32.const 6) (call $string (i32.const 40) (i32.const 7) (i32.const 144) (i32.const 12))))
        (call $assert (i32.eq (i32.const 169) (i32.load8_u (i32.const 149))))
        (call $assert (i32.eq (i32.const 7) (call $get (i32.const 56) (i32.const 7))))
        (call $assert (i32.eq (i32.const 12) (call $asset (i32.const 56) (i32.const 7) (i32.const 144) (i32.const 12))))
        (call $assert (i32.eq (i32.const 8) (call $get (i32.const 170) (i32.const 6))))
        (call $assert (i32.eq (i32.const 13) (i32.load (i32.const 112))))
        (call $assert (i32.eq (i32.const 13) (call $prefab (i32.const 170) (i32.const 6) (i32.const 144) (i32.const 16))))
        (call $assert (i32.eq (i32.const 104) (i32.load8_u (i32.const 144))))
        (call $assert (i32.eq (i32.const 112) (i32.load8_u (i32.const 156))))
        (call $assert (i32.eqz (call $prefab (i32.const 184) (i32.const 15) (i32.const 144) (i32.const 16))))
        (call $assert (i32.eqz (call $set (i32.const 170) (i32.const 6) (i32.const 5) (i32.const 72) (i32.const 6))))
        (call $assert (i32.eqz (call $get (i32.const 96) (i32.const 6))))
        (call $assert (i32.eqz (call $read (i32.const 1) (i32.const 21) (i32.const 32) (i32.const 5) (i32.const 112))))
        (call $assert (i32.eqz (call $set (i32.const 96) (i32.const 6) (i32.const 4) (i32.const 1) (i32.const 0))))
        (call $assert (i32.eqz (call $set (i32.const 56) (i32.const 7) (i32.const 5) (i32.const 72) (i32.const 6))))
        (call $assert (i32.eqz (call $set (i32.const 32) (i32.const 5) (i32.const 1) (i32.const 1) (i32.const 0))))
        (call $assert (i32.eqz (call $set (i32.const 32) (i32.const 5) (i32.const 4) (i32.const 99) (i32.const 0))))
        (if (i64.eq (local.get 0) (i64.const 2)) (then
            (call $assert (call $set (i32.const 40) (i32.const 7) (i32.const 5) (i32.const 80) (i32.const 5)))
            (drop (call $set (i32.const 40) (i32.const 7) (i32.const 5) (i32.const 65535) (i32.const 2)))))"#,
    );
    let engine = PluginEngine::new()?;
    let module = engine.compile(&bytes)?;
    let mut guest =
        module.instantiate_with_declared_properties(Capabilities::default(), Some(declared()))?;
    run(&mut guest, 1)?;
    guest.finish_declared_properties(true);
    let error = run(&mut guest, 2).unwrap_err();
    assert!(
        error.to_string().contains("value is out of bounds"),
        "{error:#}"
    );
    let current = guest.store.data().declared.as_ref().unwrap();
    assert_eq!(
        current.get(current.slot("score").unwrap()),
        ValueRef::Integer(16_777_219)
    );
    assert_eq!(
        current.get(current.slot("caption").unwrap()),
        ValueRef::String("cafeé")
    );
    Ok(())
}

#[test]
fn wasm_declared_script_properties_require_a_declared_attachment() -> Result<()> {
    let bytes = fixture(
        &format!("{IMPORTS}{INPUT}"),
        r#"
        (call $assert (i32.eqz (call $get (i32.const 32) (i32.const 5))))
        (call $assert (i32.eqz (call $set (i32.const 32) (i32.const 5) (i32.const 4) (i32.const 16777219) (i32.const 0))))"#,
    );
    let engine = PluginEngine::new()?;
    let module = engine.compile(&bytes)?;
    run(&mut module.instantiate(Capabilities::default())?, 1)?;
    module
        .instantiate_with_declared_properties(Capabilities::default(), Some(declared()))?
        .step(1, &[])?;
    Ok(())
}
