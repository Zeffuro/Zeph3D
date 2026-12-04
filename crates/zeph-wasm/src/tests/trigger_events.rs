use std::cell::Cell;

use zeph_gameplay::runtime_entities::{
    RayError, RayHit3d, RayQuery3d, RuntimeEntity, TriggerEvent, TriggerPhase, host,
};

use super::*;

const IMPORTS: &str = r#"
    (import "zeph_trigger_events_v1" "event_at" (func $event (param i32 i32 i32) (result i32)))
    (import "zeph_trigger_events_v1" "read_trigger_id" (func $id (param i32 i32 i32) (result i32)))"#;
const MEMORY: &str = r#"(memory (export "memory") 1)"#;
const SENSOR: u64 = 0xff00_0123_4567_89ab;
const ACTOR: u64 = 0xeeee_1111_2222_3333;

struct Queries<'a> {
    rows: &'a [(TriggerEvent, Option<&'a str>)],
    outline: Cell<Option<bool>>,
}

impl<'a> Queries<'a> {
    fn new(rows: &'a [(TriggerEvent, Option<&'a str>)]) -> Self {
        Self {
            rows,
            outline: Cell::new(None),
        }
    }
}

impl host::QueryContext for Queries<'_> {
    fn cast_ray_3d(&self, _: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
        Err(RayError::Unavailable)
    }

    fn translation(&self, entity: RuntimeEntity) -> Option<[f32; 3]> {
        (entity.opaque() == ACTOR && !self.rows.is_empty()).then_some([10., 20., -30.])
    }

    fn set_outline_enabled(&self, entity: RuntimeEntity, enabled: bool) -> bool {
        if self.translation(entity).is_none() {
            return false;
        }
        self.outline.set(Some(enabled));
        true
    }

    fn trigger_event(&self, index: usize) -> Option<TriggerEvent> {
        self.rows.get(index).map(|row| row.0)
    }

    fn trigger_id(&self, index: usize) -> Option<&str> {
        self.rows.get(index)?.1
    }
}

fn row(phase: TriggerPhase, trigger_entity: u64, actor: u64) -> TriggerEvent {
    TriggerEvent {
        phase,
        trigger_entity: RuntimeEntity::from_opaque(trigger_entity),
        actor: RuntimeEntity::from_opaque(actor),
    }
}

#[test]
fn wasm_trigger_events_preserve_snapshot_order_ids_and_handles() -> Result<()> {
    let bytes = binary(&format!(
        r#"(module {IMPORTS}
            (import "zeph_runtime_entities_v1" "translation" (func $translate (param i64 i32 i32) (result i32)))
            (import "zeph_runtime_entities_v1" "set_outline_enabled" (func $outline (param i64 i32) (result i32)))
            {MEMORY}
            (global $actor (mut i64) (i64.const 0))
            (func $eq (param i32 i32)
                (if (i32.ne (local.get 0) (local.get 1)) (then unreachable)))
            (func $eq64 (param i64 i64)
                (if (i64.ne (local.get 0) (local.get 1)) (then unreachable)))
            (func $row (param $index i32) (param $phase i32) (param $sensor i64) (param $actor i64)
                (call $eq (call $event (local.get $index) (i32.const 1) (i32.const 20)) (i32.const 1))
                (call $eq (i32.load align=1 (i32.const 1)) (local.get $phase))
                (call $eq64 (i64.load align=1 (i32.const 5)) (local.get $sensor))
                (call $eq64 (i64.load align=1 (i32.const 13)) (local.get $actor))
                (call $eq (i32.load8_u (i32.const 21)) (i32.const 7)))
            (func (export "abi_version") (result i32) i32.const 1)
            (func (export "update") (param $tick i64)
                (if (i64.ne (local.get $tick) (i64.const 1)) (then
                    (call $eq (call $event (i32.const 0) (i32.const -1) (i32.const 0)) (i32.const 0))
                    (call $eq (call $id (i32.const 0) (i32.const -1) (i32.const 0)) (i32.const -1))
                    (call $eq (call $translate (global.get $actor) (i32.const 48) (i32.const 12)) (i32.const 0))
                    (call $eq (call $outline (global.get $actor) (i32.const 0)) (i32.const 0))
                    (return)))
                (i32.store8 (i32.const 21) (i32.const 7))
                (call $row (i32.const 0) (i32.const 2) (i64.const {SENSOR}) (i64.const {ACTOR}))
                (global.set $actor (i64.load align=1 (i32.const 13)))
                (call $row (i32.const 1) (i32.const 1) (i64.const 0) (i64.const {ACTOR}))
                (call $row (i32.const 2) (i32.const 3) (i64.const {SENSOR}) (i64.const 0))
                (call $eq (call $event (i32.const 3) (i32.const 1) (i32.const 20)) (i32.const 0))
                (call $eq (i32.load align=1 (i32.const 1)) (i32.const 3))
                (call $eq (call $event (i32.const -1) (i32.const -1) (i32.const 20)) (i32.const 0))
                (call $row (i32.const 0) (i32.const 2) (i64.const {SENSOR}) (i64.const {ACTOR}))
                (i32.store8 (i32.const 32) (i32.const 7))
                (i32.store8 (i32.const 45) (i32.const 7))
                (call $eq (call $id (i32.const 0) (i32.const -1) (i32.const 0)) (i32.const 13))
                (call $eq (call $id (i32.const 0) (i32.const 32) (i32.const 12)) (i32.const 13))
                (call $eq (i32.load8_u (i32.const 32)) (i32.const 7))
                (call $eq (call $id (i32.const 0) (i32.const 32) (i32.const 14)) (i32.const 13))
                (call $eq (i32.load (i32.const 32)) (i32.const 0x6c6c6168))
                (call $eq (i32.load (i32.const 36)) (i32.const 0x6e65732f))
                (call $eq (i32.load (i32.const 40)) (i32.const 0x2d726f73))
                (call $eq (i32.load8_u (i32.const 44)) (i32.const 97))
                (call $eq (i32.load8_u (i32.const 45)) (i32.const 7))
                (call $eq (call $id (i32.const 1) (i32.const 32) (i32.const 13)) (i32.const -1))
                (call $eq (i32.load (i32.const 32)) (i32.const 0x6c6c6168))
                (call $eq (call $id (i32.const -1) (i32.const 32) (i32.const 13)) (i32.const -1))
                (call $eq (call $translate (global.get $actor) (i32.const 48) (i32.const 12)) (i32.const 1))
                (call $eq (i32.load (i32.const 48)) (i32.reinterpret_f32 (f32.const 10)))
                (call $eq (call $outline (global.get $actor) (i32.const 1)) (i32.const 1))))"#
    ));
    let mut guest = Plugin::new(&bytes, Capabilities::default())?;
    assert!(guest.uses_runtime_entities());
    assert!(guest.uses_trigger_events());
    let rows = [
        (
            row(TriggerPhase::Exited, SENSOR, ACTOR),
            Some("hall/sensor-a"),
        ),
        (row(TriggerPhase::Entered, 0, ACTOR), None),
        (row(TriggerPhase::Interacted, SENSOR, 0), Some("sensor-b")),
    ];
    let queries = Queries::new(&rows);
    host::with_queries(&queries, || guest.step(1, &[]).map(|_| ()))?;
    assert_eq!(queries.outline.get(), Some(true));
    let empty = Queries::new(&[]);
    host::with_queries(&empty, || guest.step(2, &[]).map(|_| ()))?;
    assert_eq!(empty.outline.get(), None);
    guest.step(3, &[])?;
    Ok(())
}

#[test]
fn wasm_trigger_events_validate_buffers_and_update_phase() -> Result<()> {
    let engine = PluginEngine::new()?;
    let rows = [(row(TriggerPhase::Entered, SENSOR, ACTOR), Some("gate"))];
    let queries = Queries::new(&rows);
    for (memory, body, diagnostic) in [
        (
            MEMORY,
            "(drop (call $event (i32.const 0) (i32.const 0) (i32.const 19)))",
            "output is too small",
        ),
        (
            MEMORY,
            "(drop (call $event (i32.const 0) (i32.const -2) (i32.const 20)))",
            "output is out of bounds",
        ),
        (
            MEMORY,
            "(drop (call $id (i32.const 0) (i32.const 65533) (i32.const 4)))",
            "output is out of bounds",
        ),
        (
            "",
            "(drop (call $event (i32.const 0) (i32.const 0) (i32.const 20)))",
            "need exported memory",
        ),
        (
            "",
            "(drop (call $id (i32.const 0) (i32.const 0) (i32.const 4)))",
            "need exported memory",
        ),
    ] {
        let bytes = fixture(&format!("{IMPORTS} {memory}"), body);
        let mut guest = engine
            .compile(&bytes)?
            .instantiate(Capabilities::default())?;
        assert!(guest.uses_trigger_events());
        assert!(guest.uses_runtime_entities());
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
    for import in ["$event", "$id"] {
        let bytes = fixture(
            &format!(
                "{IMPORTS} {MEMORY} (func $start (drop (call {import} (i32.const 0) (i32.const 0) (i32.const 20)))) (start $start)"
            ),
            "",
        );
        let module = engine.compile(&bytes)?;
        let error = host::with_queries(&queries, || {
            module.instantiate(Capabilities::default()).err().unwrap()
        });
        assert!(
            error.to_string().contains("only during update"),
            "{error:#}"
        );
    }
    Ok(())
}
