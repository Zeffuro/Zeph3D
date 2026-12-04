use zeph_gameplay::properties::{ANIMATION_COMPONENT_ID, PropertyKey, PropertyValue};

use super::*;

const CHILD: u64 = TOKEN + 1;
const HAS_COMPONENT: &str = r#"
    (import "zeph_runtime_entities_v1" "has_component" (func $has (param i64 i32 i32) (result i32)))
"#;
const IMPORTS: &str = r#"
    (import "zeph_runtime_entities_v1" "child" (func $child (param i64 i32) (result i64)))
    (import "zeph_runtime_entities_v1" "read_property" (func $read (param i64 i32 i32) (result i32)))
    (import "zeph_runtime_entities_v1" "write_property" (func $write (param i64 i32 i32 i32 i32 i32) (result i32)))
    (import "zeph_runtime_entities_v1" "resolve_component_field" (func $resolve (param i64 i32 i32 i32 i32) (result i32)))
    (import "zeph_runtime_entities_v1" "read_component_field" (func $field (param i64 i32 i32 i32 i32 i32) (result i32)))
    (import "zeph_runtime_entities_v1" "read_component_text" (func $text (param i64 i32 i32 i32 i32 i32 i32) (result i32)))
    (import "zeph_runtime_entities_v1" "write_component_field" (func $set (param i64 i32 i32 i32 i32 i32 i32 i32 i32) (result i32)))
"#;

struct Live {
    lit: Cell<bool>,
    outlined: Cell<bool>,
}

impl host::QueryContext for Live {
    fn cast_ray_3d(&self, _: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
        Ok(None)
    }

    fn translation(&self, _entity: RuntimeEntity) -> Option<[f32; 3]> {
        None
    }

    fn set_outline_enabled(&self, _entity: RuntimeEntity, _enabled: bool) -> bool {
        false
    }

    fn child(&self, entity: RuntimeEntity, index: usize) -> Option<RuntimeEntity> {
        (entity.opaque() == TOKEN && index == 0).then(|| RuntimeEntity::from_opaque(CHILD).unwrap())
    }

    fn property(&self, entity: RuntimeEntity, key: PropertyKey) -> Option<PropertyValue> {
        if entity.opaque() != CHILD {
            return None;
        }
        match key {
            PropertyKey::Scale => Some(PropertyValue::Vector3([1.0, 2.0, 3.0])),
            PropertyKey::OutlineEnabled => Some(PropertyValue::Bool(self.outlined.get())),
            _ => None,
        }
    }

    fn set_property(
        &self,
        entity: RuntimeEntity,
        key: PropertyKey,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        if entity.opaque() == CHILD
            && key == PropertyKey::OutlineEnabled
            && let PropertyValue::Bool(outlined) = value
        {
            self.outlined.set(outlined);
            return Ok(());
        }
        Err("unavailable test property")
    }

    fn component_property(
        &self,
        entity: RuntimeEntity,
        component: &str,
        field: &str,
    ) -> Option<PropertyValue> {
        (entity.opaque() == CHILD && component == ANIMATION_COMPONENT_ID && field == "lit")
            .then(|| PropertyValue::Bool(self.lit.get()))
    }

    fn has_component(&self, entity: RuntimeEntity, component: &str) -> bool {
        entity.opaque() == CHILD && component == "example/gadget"
    }

    fn component_text(&self, entity: RuntimeEntity, component: &str, field: &str) -> Option<&str> {
        (entity.opaque() == CHILD && component == ANIMATION_COMPONENT_ID && field == "state")
            .then_some("Lumé")
    }

    fn set_component_property(
        &self,
        entity: RuntimeEntity,
        component: &str,
        field: &str,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        if self.component_property(entity, component, field).is_some()
            && let PropertyValue::Bool(lit) = value
        {
            self.lit.set(lit);
            return Ok(());
        }
        Err("unavailable test component field")
    }
}

#[test]
fn wasm_runtime_component_lookup_links_on_its_own_and_rechecks_liveness() -> Result<()> {
    let bytes = fixture(
        &format!(
            r#"{HAS_COMPONENT}
            (memory (export "memory") 1)
            (data (i32.const 0) "example/gadget")
            (func $eq (param i32 i32)
                (if (i32.ne (local.get 0) (local.get 1)) (then unreachable)))"#
        ),
        &format!(
            r#"
            (call $eq (call $has (i64.const {CHILD}) (i32.const 0) (i32.const 14))
                (i64.eq (local.get 0) (i64.const 1)))
            (call $eq (call $has (i64.const 0) (i32.const 0) (i32.const 14)) (i32.const 0))
            (call $eq (call $has (i64.const {TOKEN}) (i32.const 0) (i32.const 14)) (i32.const 0))
            (call $eq (call $has (i64.const {CHILD}) (i32.const 0) (i32.const 13)) (i32.const 0))
            (call $eq (call $has (i64.const {CHILD}) (i32.const -1) (i32.const 97)) (i32.const 0))"#
        ),
    );
    let module = PluginEngine::new()?.compile(&bytes)?;
    assert!(module.uses_runtime_component_fields());
    let mut guest = module.instantiate(Capabilities::default())?;
    let live = Live {
        lit: Cell::new(false),
        outlined: Cell::new(false),
    };
    host::with_queries(&live, || guest.step(1, &[]))?;
    guest.step(2, &[])?;
    Ok(())
}

#[test]
fn wasm_runtime_properties_recheck_handles_and_marshal_component_values() -> Result<()> {
    let bytes = fixture(
        &format!(
            r#"{IMPORTS}
            (memory (export "memory") 1)
            (data (i32.const 0) "{ANIMATION_COMPONENT_ID}")
            (data (i32.const 32) "state")
            (data (i32.const 40) "lit")
            (data (i32.const 48) "state")
            (global $entity (mut i64) (i64.const 0))
            (func $eq (param i32 i32)
                (if (i32.ne (local.get 0) (local.get 1)) (then unreachable)))
            (func $read_lit (result i32)
                (call $field (global.get $entity) (i32.const 0) (i32.const 28)
                    (i32.const 40) (i32.const 3) (i32.const 64)))
            (func $set_lit (param $value i32) (result i32)
                (call $set (global.get $entity) (i32.const 0) (i32.const 28)
                    (i32.const 40) (i32.const 3) (i32.const 1) (local.get $value) (i32.const 0) (i32.const 0)))
            (func $read_state (param $capacity i32) (result i32)
                (call $text (global.get $entity) (i32.const 0) (i32.const 28)
                    (i32.const 32) (i32.const 5) (i32.const 32) (local.get $capacity)))
            (func $resolve_state (result i32)
                (call $resolve (global.get $entity) (i32.const 0) (i32.const 28)
                    (i32.const 32) (i32.const 5)))"#
        ),
        &format!(
            r#"
            (if (i64.eq (local.get 0) (i64.const 2)) (then
                (call $eq (call $read_lit) (i32.const 0))
                (call $eq (call $set_lit (i32.const 0)) (i32.const 0))
                (call $eq (call $resolve_state) (i32.const 0))
                (return)))
            (global.set $entity (call $child (i64.const {TOKEN}) (i32.const 0)))
            (if (i64.ne (global.get $entity) (i64.const {CHILD})) (then unreachable))
            (if (i64.ne (call $child (i64.const {TOKEN}) (i32.const 1)) (i64.const 0)) (then unreachable))
            (call $eq (call $read (global.get $entity) (i32.const 3) (i32.const 64)) (i32.const 3))
            (call $eq (i32.load (i32.const 68)) (i32.reinterpret_f32 (f32.const 2)))
            (call $eq (call $read (global.get $entity) (i32.const 99) (i32.const 64)) (i32.const 0))
            (call $eq (call $write (global.get $entity) (i32.const 4) (i32.const 1)
                (i32.const 1) (i32.const 0) (i32.const 0)) (i32.const 1))
            (call $eq (call $read (global.get $entity) (i32.const 4) (i32.const 64)) (i32.const 1))
            (call $eq (i32.load (i32.const 64)) (i32.const 1))
            (call $eq (call $read_lit) (i32.const 1))
            (call $eq (i32.load (i32.const 64)) (i32.const 0))
            (call $eq (call $set_lit (i32.const 2)) (i32.const 0))
            (call $eq (call $set_lit (i32.const 1)) (i32.const 1))
            (call $eq (call $read_lit) (i32.const 1))
            (call $eq (i32.load (i32.const 64)) (i32.const 1))
            (call $eq (call $resolve_state) (i32.const 1))
            (call $eq (call $read_state (i32.const 4)) (i32.const 5))
            (call $eq (i32.load8_u (i32.const 32)) (i32.const 115))
            (call $eq (call $read_state (i32.const 5)) (i32.const 5))
            (call $eq (i32.load8_u (i32.const 35)) (i32.const 195))
            (call $eq (i32.load8_u (i32.const 36)) (i32.const 169))
            (memory.copy (i32.const 32) (i32.const 48) (i32.const 5))"#
        ),
    );
    let module = PluginEngine::new()?.compile(&bytes)?;
    assert!(module.uses_runtime_component_fields());
    let mut guest = module.instantiate(Capabilities::default())?;
    assert!(guest.uses_runtime_component_fields());
    let live = Live {
        lit: Cell::new(false),
        outlined: Cell::new(false),
    };
    host::with_queries(&live, || guest.step(1, &[]))?;
    assert!(live.lit.get());
    assert!(live.outlined.get());
    guest.step(2, &[])?;
    Ok(())
}

#[test]
fn wasm_runtime_properties_reject_invalid_guest_memory() -> Result<()> {
    let engine = PluginEngine::new()?;
    let live = Live {
        lit: Cell::new(false),
        outlined: Cell::new(false),
    };
    for (body, expected) in [
        (
            format!("(drop (call $has (i64.const {CHILD}) (i32.const 65535) (i32.const 2)))"),
            "identifier is out of bounds",
        ),
        (
            format!("(drop (call $has (i64.const {CHILD}) (i32.const 31) (i32.const 1)))"),
            "identifier is not UTF-8",
        ),
        (
            format!("(drop (call $read (i64.const {CHILD}) (i32.const 3) (i32.const 65525)))"),
            "output is out of bounds",
        ),
        (
            format!(
                "(drop (call $resolve (i64.const {CHILD}) (i32.const 31) (i32.const 1) (i32.const 32) (i32.const 5)))"
            ),
            "identifier is not UTF-8",
        ),
        (
            format!(
                "(drop (call $text (i64.const {CHILD}) (i32.const 0) (i32.const 28) (i32.const 32) (i32.const 5) (i32.const 65532) (i32.const 5)))"
            ),
            "text output is out of bounds",
        ),
    ] {
        let bytes = fixture(
            &format!(
                r#"{HAS_COMPONENT}{IMPORTS}
                (memory (export "memory") 1)
                (data (i32.const 0) "{ANIMATION_COMPONENT_ID}")
                (data (i32.const 31) "\ffstate")"#
            ),
            &body,
        );
        let mut guest = engine
            .compile(&bytes)?
            .instantiate(Capabilities::default())?;
        let error = host::with_queries(&live, || guest.step(1, &[])).unwrap_err();
        assert!(error.to_string().contains(expected), "{error:#}");
    }
    Ok(())
}
