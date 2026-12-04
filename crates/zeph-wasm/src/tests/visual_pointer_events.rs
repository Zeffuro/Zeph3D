use zeph_gameplay::runtime_entities::{
    RayError, RayHit3d, RayQuery3d, RuntimeEntity, host,
    visual_pointer_events::{Event, Phase},
};

use super::{Capabilities, PluginEngine, Result, binary, fixture};

const IMPORT: &str = r#"(import "zeph_visual_pointer_events_v1" "event_at" (func $event (param i32 i32 i32) (result i32)))"#;
const MEMORY: &str = r#"(memory (export "memory") 1)"#;
const TARGET: u64 = 0xff00_0123_4567_89ab;

struct Queries<'a>(&'a [Event]);

impl host::QueryContext for Queries<'_> {
    fn cast_ray_3d(&self, _: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
        Err(RayError::Unavailable)
    }

    fn translation(&self, entity: RuntimeEntity) -> Option<[f32; 3]> {
        (entity.opaque() == TARGET).then_some([10., 20., -30.])
    }

    fn set_outline_enabled(&self, _: RuntimeEntity, _: bool) -> bool {
        false
    }

    fn visual_pointer_event(&self, index: usize) -> Option<Event> {
        self.0.get(index).copied()
    }
}

#[test]
fn wasm_visual_pointer_events_preserve_optional_handles_and_wire_order() -> Result<()> {
    let bytes = binary(&format!(
        r#"(module {IMPORT}
            (import "zeph_runtime_entities_v1" "translation" (func $translate (param i64 i32 i32) (result i32)))
            {MEMORY}
            (func $assert (param i32)
                (if (i32.eqz (local.get 0)) (then unreachable)))
            (func $row (param $index i32) (param $phase i32) (param $entity i64)
                (call $assert (i32.eq (call $event (local.get $index) (i32.const 1) (i32.const 12)) (i32.const 1)))
                (call $assert (i32.eq (i32.load align=1 (i32.const 1)) (local.get $phase)))
                (call $assert (i64.eq (i64.load align=1 (i32.const 5)) (local.get $entity)))
                (call $assert (i32.eq (i32.load8_u (i32.const 13)) (i32.const 7))))
            (func (export "abi_version") (result i32) i32.const 1)
            (func (export "update") (param $tick i64)
                (if (i64.ne (local.get $tick) (i64.const 1)) (then
                    (call $assert (i32.eqz (call $event (i32.const 0) (i32.const -1) (i32.const 0))))
                    (return)))
                (i32.store8 (i32.const 13) (i32.const 7))
                (call $row (i32.const 0) (i32.const 2) (i64.const 0))
                (call $row (i32.const 1) (i32.const 1) (i64.const {TARGET}))
                (call $assert (i32.eqz (call $event (i32.const 2) (i32.const -1) (i32.const 0))))
                (call $assert (i32.eqz (call $event (i32.const -1) (i32.const -1) (i32.const 0))))
                (call $assert (i32.eq (call $translate (i64.load align=1 (i32.const 5)) (i32.const 32) (i32.const 12)) (i32.const 1)))
                (call $assert (f32.eq (f32.load (i32.const 36)) (f32.const 20)))))"#
    ));
    let engine = PluginEngine::new()?;
    let module = engine.compile(&bytes)?;
    assert!(module.uses_visual_pointer_events());
    assert!(!module.uses_trigger_events());
    let mut guest = module.instantiate(Capabilities::default())?;
    assert!(guest.uses_visual_pointer_events());
    let rows = [
        Event {
            phase: Phase::Exited,
            entity: None,
        },
        Event {
            phase: Phase::Entered,
            entity: RuntimeEntity::from_opaque(TARGET),
        },
    ];
    host::with_queries(&Queries(&rows), || guest.step(1, &[]).map(|_| ()))?;
    host::with_queries(&Queries(&[]), || guest.step(2, &[]).map(|_| ()))?;
    guest.step(3, &[])?;
    let legacy = engine.compile(&fixture("", ""))?;
    assert!(!legacy.uses_visual_pointer_events());
    Ok(())
}

#[test]
fn wasm_visual_pointer_events_validate_output_and_update_scope() -> Result<()> {
    let engine = PluginEngine::new()?;
    let rows = [Event {
        phase: Phase::Exited,
        entity: None,
    }];
    let queries = Queries(&rows);
    for (memory, ptr, capacity, diagnostic) in [
        (MEMORY, 0, 11, "output is too small"),
        (MEMORY, 65530, 12, "output is out of bounds"),
        ("", 0, 12, "need exported memory"),
    ] {
        let bytes = fixture(
            &format!("{IMPORT} {memory}"),
            &format!("(drop (call $event (i32.const 0) (i32.const {ptr}) (i32.const {capacity})))"),
        );
        let module = engine.compile(&bytes)?;
        assert!(module.uses_visual_pointer_events());
        let mut guest = module.instantiate(Capabilities::default())?;
        assert!(guest.uses_runtime_entities());
        let error = host::with_queries(&queries, || guest.step(1, &[]).unwrap_err());
        assert!(error.to_string().contains(diagnostic), "{error:#}");
    }
    let bytes = fixture(
        &format!(
            "{IMPORT} {MEMORY} (func $start (drop (call $event (i32.const 0) (i32.const 0) (i32.const 12)))) (start $start)"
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
    Ok(())
}
