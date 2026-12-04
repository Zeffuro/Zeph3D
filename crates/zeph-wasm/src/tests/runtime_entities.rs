use std::cell::Cell;

use zeph_gameplay::runtime_entities::{RayError, RayHit3d, RayQuery3d, RuntimeEntity, host};

use super::*;

mod properties;

const IMPORTS: &str = r#"
    (import "zeph_runtime_entities_v1" "cast_ray_3d"
        (func $ray (param f32 f32 f32 f32 f32 f32 f32 i32 i32 i32 i32) (result i32)))
    (import "zeph_runtime_entities_v1" "translation" (func $translate (param i64 i32 i32) (result i32)))
    (import "zeph_runtime_entities_v1" "set_outline_enabled" (func $outline (param i64 i32) (result i32)))"#;

const RAY: &str = r#"
    (func $cast (param $flags i32) (param $ptr i32) (param $len i32) (result i32)
        (call $ray
            (f32.const 5) (f32.const -6) (f32.const 0.25)
            (f32.const 0) (f32.const 1) (f32.const 0)
            (f32.const 9) (i32.const 0x80000005)
            (local.get $flags) (local.get $ptr) (local.get $len)))"#;

const TOKEN: u64 = 0xfedc_ba98_7654_3210;

struct Queries {
    casts: Cell<usize>,
    result: Result<Option<RayHit3d>, RayError>,
    outline: Cell<Option<bool>>,
}

impl Queries {
    fn new(result: Result<Option<RayHit3d>, RayError>) -> Self {
        Self {
            casts: Cell::new(0),
            result,
            outline: Cell::new(None),
        }
    }
}

impl host::QueryContext for Queries {
    fn cast_ray_3d(&self, ray: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
        self.casts.set(self.casts.get() + 1);
        assert_eq!(
            ray,
            RayQuery3d {
                origin: [5., -6., 0.25],
                direction: [0., 1., 0.],
                distance: 9.,
                mask: 0x8000_0005,
                include_sensors: true,
                exclude_self: true,
            }
        );
        self.result
    }

    fn translation(&self, entity: RuntimeEntity) -> Option<[f32; 3]> {
        (entity.opaque() == TOKEN).then_some([10., 20., -30.])
    }

    fn set_outline_enabled(&self, entity: RuntimeEntity, enabled: bool) -> bool {
        if entity.opaque() != TOKEN {
            return false;
        }
        self.outline.set(Some(enabled));
        true
    }
}

#[test]
fn wasm_runtime_entities_preserve_ray_results_and_reject_unavailable_targets() -> Result<()> {
    let bytes = binary(&format!(
        r#"(module {IMPORTS}
            (memory (export "memory") 1)
            (global $entity (mut i64) (i64.const 0))
            {RAY}
            (func $eq (param i32 i32)
                (if (i32.ne (local.get 0) (local.get 1)) (then unreachable)))
            (func $word (param i32 f32)
                (call $eq (i32.load (local.get 0)) (i32.reinterpret_f32 (local.get 1))))
            (func (export "abi_version") (result i32) i32.const 1)
            (func (export "update") (param $tick i64)
                (if (i64.eq (local.get $tick) (i64.const 1)) (then
                    (call $eq (call $cast (i32.const 3) (i32.const 1) (i32.const 40)) (i32.const 1))
                    (call $eq (i32.load (i32.const 1)) (i32.const 1))
                    (global.set $entity (i64.load align=1 (i32.const 5)))
                    (if (i64.ne (global.get $entity) (i64.const {TOKEN})) (then unreachable))
                    (call $word (i32.const 13) (f32.const 5))
                    (call $word (i32.const 17) (f32.const -4.5))
                    (call $word (i32.const 21) (f32.const 0.25))
                    (call $word (i32.const 25) (f32.const 0))
                    (call $word (i32.const 29) (f32.const -1))
                    (call $word (i32.const 33) (f32.const 0))
                    (call $word (i32.const 37) (f32.const 1.5))
                    (call $eq (call $translate (global.get $entity) (i32.const 48) (i32.const 12)) (i32.const 1))
                    (call $word (i32.const 48) (f32.const 10))
                    (call $word (i32.const 52) (f32.const 20))
                    (call $word (i32.const 56) (f32.const -30))
                    (call $eq (call $outline (i64.const 99) (i32.const 1)) (i32.const 0))
                    (call $eq (call $outline (global.get $entity) (i32.const 1)) (i32.const 1))
                    (call $eq (call $outline (global.get $entity) (i32.const 2)) (i32.const 0))
                    (return)))
                (if (i64.eq (local.get $tick) (i64.const 2)) (then
                    (call $eq (call $translate (global.get $entity) (i32.const 48) (i32.const 12)) (i32.const 0))
                    (call $word (i32.const 48) (f32.const 10))
                    (call $eq (call $outline (global.get $entity) (i32.const 0)) (i32.const 0))
                    (call $eq (call $cast (i32.const 3) (i32.const 1) (i32.const 40)) (i32.const -1))
                    (return)))
                (if (i64.eq (local.get $tick) (i64.const 3)) (then
                    (call $eq (call $cast (i32.const 7) (i32.const 1) (i32.const 40)) (i32.const -2))
                    (call $eq (call $cast (i32.const 3) (i32.const 1) (i32.const 40)) (i32.const -2))
                    (return)))
                (if (i64.eq (local.get $tick) (i64.const 4)) (then
                    (call $eq (call $cast (i32.const 3) (i32.const 1) (i32.const 40)) (i32.const 0))
                    (if (i64.ne (i64.load align=1 (i32.const 5)) (global.get $entity)) (then unreachable))
                    (return)))
                (call $eq (call $cast (i32.const 3) (i32.const 1) (i32.const 40)) (i32.const 1))
                (if (i64.ne (i64.load align=1 (i32.const 5)) (i64.const 0)) (then unreachable))))"#
    ));
    let engine = PluginEngine::new()?;
    let mut guest = engine
        .compile(&bytes)?
        .instantiate(Capabilities::default())?;
    assert!(guest.uses_runtime_entities());
    assert!(!guest.uses_runtime_component_fields());
    assert!(!guest.uses_trigger_events());
    let legacy = engine
        .compile(&fixture("", ""))?
        .instantiate(Capabilities::default())?;
    assert!(!legacy.uses_runtime_entities());
    assert!(!legacy.uses_trigger_events());

    let hit = RayHit3d {
        entity: RuntimeEntity::from_opaque(TOKEN),
        position: [5., -4.5, 0.25],
        normal: [0., -1., 0.],
        distance: 1.5,
    };
    let live = Queries::new(Ok(Some(hit)));
    host::with_queries(&live, || guest.step(1, &[]).map(|_| ()))?;
    assert_eq!(live.outline.get(), Some(true));
    guest.step(2, &[])?;
    assert_eq!(live.casts.get(), 1);

    let invalid = Queries::new(Err(RayError::InvalidQuery));
    host::with_queries(&invalid, || guest.step(3, &[]).map(|_| ()))?;
    assert_eq!(invalid.casts.get(), 1);

    let miss = Queries::new(Ok(None));
    host::with_queries(&miss, || guest.step(4, &[]).map(|_| ()))?;

    let anonymous = Queries::new(Ok(Some(RayHit3d {
        entity: None,
        ..hit
    })));
    host::with_queries(&anonymous, || guest.step(5, &[]).map(|_| ()))?;
    Ok(())
}

#[test]
fn wasm_runtime_entities_validate_guest_memory_and_update_phase() -> Result<()> {
    let engine = PluginEngine::new()?;
    let queries = Queries::new(Ok(None));
    let memory = r#"(memory (export "memory") 1)"#;
    for (memory, body, diagnostic) in [
        (
            memory,
            "(drop (call $cast (i32.const 3) (i32.const 0) (i32.const 39)))",
            "output is too small",
        ),
        (
            memory,
            "(drop (call $cast (i32.const 3) (i32.const -1) (i32.const 40)))",
            "output is out of bounds",
        ),
        (
            memory,
            "(drop (call $translate (i64.const 1) (i32.const 65525) (i32.const 12)))",
            "output is out of bounds",
        ),
        (
            "",
            "(drop (call $cast (i32.const 3) (i32.const 0) (i32.const 40)))",
            "need exported memory",
        ),
    ] {
        let bytes = fixture(&format!("{IMPORTS} {memory} {RAY}"), body);
        let mut guest = engine
            .compile(&bytes)?
            .instantiate(Capabilities::default())?;
        let error = host::with_queries(&queries, || guest.step(1, &[]).unwrap_err());
        assert!(error.to_string().contains(diagnostic), "{error:#}");
        assert!(
            guest
                .step(2, &[])
                .unwrap_err()
                .to_string()
                .contains("faulted")
        );
    }
    let bytes = fixture(
        &format!(
            "{IMPORTS} {memory} {RAY} (func $start (drop (call $outline (i64.const {TOKEN}) (i32.const 1)))) (start $start)"
        ),
        "",
    );
    let module = engine.compile(&bytes)?;
    let error = host::with_queries(&queries, || {
        module.instantiate(Capabilities::default()).err()
    })
    .expect("the capability is closed during guest start");
    assert!(
        error.to_string().contains("only during update"),
        "{error:#}"
    );
    assert_eq!(queries.casts.get(), 0);
    assert_eq!(queries.outline.get(), None);
    Ok(())
}
