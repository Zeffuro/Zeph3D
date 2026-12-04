use super::*;

mod catalog;
mod entity_properties;
mod entity_references;
mod input;
mod outline;
mod runtime_entities;
mod trigger_events;
mod visual_pointer_events;

const MOVES: Capabilities = Capabilities {
    read_positions: false,
    move_actors: true,
};
const ACTORS: [Actor; 2] = [
    Actor {
        id: 1,
        position: [1., 2., 3.],
        movable: true,
    },
    Actor {
        id: u32::MAX,
        position: [4., 5., 6.],
        movable: false,
    },
];

fn binary(text: &str) -> Vec<u8> {
    wat::parse_str(text).expect("valid WAT fixture")
}

fn fixture(imports: &str, body: &str) -> Vec<u8> {
    binary(&format!(
        r#"(module {imports}
            (func (export "abi_version") (result i32) i32.const 1)
            (func (export "update") (param i64) {body}))"#
    ))
}

const MOVE_IMPORT: &str = r#"(import "zeph_v1" "move_actor" (func $move (param i32 f32 f32 f32)))"#;
const READ_IMPORT: &str =
    r#"(import "zeph_v1" "position" (func $pos (param i32 i32) (result f32)))"#;
const MOVE_ONE: &str = "(call $move (i32.const 1) (f32.const 2) (f32.const 3) (f32.const 4))";

#[test]
fn entity_properties_read_stable_ids_and_enforce_type_and_buffer_rules() -> Result<()> {
    let bytes = binary(
        r#"(module
            (import "zeph_properties_v1" "property_entity" (func $entity (param i32 i32 i32 i32) (result i32)))
            (import "zeph_properties_v1" "property_string" (func $text (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 0) "targetunset")
            (data (i32.const 32) "?")
            (data (i32.const 128) "?")
            (func (export "abi_version") (result i32) i32.const 1)
            (func $assert (param i32)
                (if (i32.eqz (local.get 0)) (then unreachable)))
            (func (export "update") (param $tick i64) (local $index i32)
                (if (i64.eq (local.get $tick) (i64.const 2)) (then
                    (drop (call $entity (i32.const 0) (i32.const 6) (i32.const 64) (i32.const 63)))
                    (return)))
                (if (i64.eq (local.get $tick) (i64.const 3)) (then
                    (drop (call $entity (i32.const 0) (i32.const 6) (i32.const 65535) (i32.const 64)))
                    (return)))
                (if (i64.eq (local.get $tick) (i64.const 4)) (then
                    (drop (call $text (i32.const 0) (i32.const 6) (i32.const 64) (i32.const 64)))
                    (return)))
                (call $assert (i32.eq (i32.const 64)
                    (call $entity (i32.const 0) (i32.const 6) (i32.const -1) (i32.const 0))))
                (call $assert (i32.eqz
                    (call $entity (i32.const 6) (i32.const 5) (i32.const 32) (i32.const 64))))
                (call $assert (i32.eq (i32.const 63) (i32.load8_u (i32.const 32))))
                (call $assert (i32.eq (i32.const 64)
                    (call $entity (i32.const 0) (i32.const 6) (i32.const 64) (i32.const 64))))
                (loop $check
                    (call $assert (i32.eq (i32.const 97)
                        (i32.load8_u (i32.add (i32.const 64) (local.get $index)))))
                    (local.set $index (i32.add (local.get $index) (i32.const 1)))
                    (br_if $check (i32.lt_u (local.get $index) (i32.const 64))))
                (call $assert (i32.eq (i32.const 63) (i32.load8_u (i32.const 128))))))"#,
    );
    let module = PluginEngine::new()?.compile(&bytes)?;
    let instantiate = |value| {
        module.instantiate_with_properties(
            Capabilities::default(),
            Some(BTreeMap::from([
                ("target".into(), value),
                ("unset".into(), PropertyValue::Entity(None)),
            ])),
        )
    };
    let target = PropertyValue::Entity(Some("a".repeat(64)));
    instantiate(target.clone())?.step(1, &[])?;
    for (tick, diagnostic) in [
        (2, "entity buffer is too small"),
        (3, "entity output is out of bounds"),
        (4, "expected a string Wasm property"),
    ] {
        let error = instantiate(target.clone())?.step(tick, &[]).unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error:#}");
    }
    let error = instantiate(PropertyValue::String("a".repeat(64)))?
        .step(1, &[])
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expected an entity Wasm property"),
        "{error:#}"
    );
    for invalid in [
        String::new(),
        "nested/id".into(),
        "é".into(),
        "a".repeat(65),
    ] {
        assert!(instantiate(PropertyValue::Entity(Some(invalid))).is_err());
    }
    Ok(())
}

#[test]
fn asset_properties_read_qualified_ids_and_enforce_type_and_buffer_rules() -> Result<()> {
    let id = zeph_asset::AssetId::parse(format!("texture/{}", "a".repeat(247)))?;
    let bytes = binary(&format!(
        r#"(module
            (import "zeph_properties_v1" "property_asset" (func $asset (param i32 i32 i32 i32) (result i32)))
            (import "zeph_properties_v1" "property_entity" (func $entity (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 0) "iconunset")
            (data (i32.const 511) "?")
            (data (i32.const 767) "?")
            (data (i32.const 1024) "{id}")
            (func (export "abi_version") (result i32) i32.const 1)
            (func $assert (param i32)
                (if (i32.eqz (local.get 0)) (then unreachable)))
            (func (export "update") (param $tick i64) (local $i i32)
                (if (i64.eq (local.get $tick) (i64.const 2)) (then
                    (drop (call $asset (i32.const 0) (i32.const 4) (i32.const 512) (i32.const 254)))
                    (return)))
                (if (i64.eq (local.get $tick) (i64.const 3)) (then
                    (drop (call $asset (i32.const 0) (i32.const 4) (i32.const 65535) (i32.const 255)))
                    (return)))
                (if (i64.eq (local.get $tick) (i64.const 4)) (then
                    (drop (call $entity (i32.const 0) (i32.const 4) (i32.const 512) (i32.const 255)))
                    (return)))
                (call $assert (i32.eq (i32.const 255)
                    (call $asset (i32.const 0) (i32.const 4) (i32.const -1) (i32.const 0))))
                (call $assert (i32.eqz
                    (call $asset (i32.const 4) (i32.const 5) (i32.const 511) (i32.const 255))))
                (call $assert (i32.eq (i32.const 255)
                    (call $asset (i32.const 0) (i32.const 4) (i32.const 512) (i32.const 255))))
                (loop $check
                    (call $assert (i32.eq
                        (i32.load8_u (i32.add (i32.const 1024) (local.get $i)))
                        (i32.load8_u (i32.add (i32.const 512) (local.get $i)))))
                    (local.set $i (i32.add (local.get $i) (i32.const 1)))
                    (br_if $check (i32.lt_u (local.get $i) (i32.const 255))))
                (call $assert (i32.eq (i32.const 63) (i32.load8_u (i32.const 511))))
                (call $assert (i32.eq (i32.const 63) (i32.load8_u (i32.const 767))))))"#,
    ));
    let module = PluginEngine::new()?.compile(&bytes)?;
    let instantiate = |icon| {
        module.instantiate_with_properties(
            Capabilities::default(),
            Some(BTreeMap::from([
                ("icon".into(), icon),
                ("unset".into(), PropertyValue::Asset(None)),
            ])),
        )
    };
    let asset = PropertyValue::Asset(Some(id.clone()));
    instantiate(asset.clone())?.step(1, &[])?;
    for (tick, diagnostic) in [
        (2, "asset buffer is too small"),
        (3, "asset output is out of bounds"),
        (4, "expected an entity Wasm property"),
    ] {
        let error = instantiate(asset.clone())?.step(tick, &[]).unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error:#}");
    }
    let error = instantiate(PropertyValue::String(id.into()))?
        .step(1, &[])
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expected an asset Wasm property"),
        "{error:#}"
    );
    assert!(
        instantiate(PropertyValue::Asset(Some(zeph_asset::AssetId::parse(
            "checker"
        )?)))
        .is_err()
    );
    Ok(())
}

#[test]
fn instances_keep_guest_state_and_apply_capabilities_independently() -> Result<()> {
    let bytes = fixture(
        &format!(
            r#"{MOVE_IMPORT} {READ_IMPORT}
                (import "zeph_v1" "actor_at" (func $at (param i32) (result i32)))
                (global $n (mut i32) (i32.const 0))"#
        ),
        r#"(global.set $n (i32.add (global.get $n) (i32.const 1)))
            (call $move (call $at (i32.const 0))
                (call $pos (call $at (i32.const 1)) (i32.const 2))
                (f32.convert_i32_u (global.get $n)) (f32.convert_i64_u (local.get 0)))"#,
    );
    let module = PluginEngine::new()?.compile(&bytes)?;
    let caps = Capabilities {
        read_positions: true,
        move_actors: true,
    };
    let mut first = module.instantiate(caps)?;
    let mut second = module.instantiate(caps)?;
    let mut denied = module.instantiate(MOVES)?;
    assert_eq!(
        first.step(5, &ACTORS)?,
        [Command {
            id: 1,
            position: [6., 1., 5.]
        }]
    );
    assert_eq!(first.step(6, &ACTORS)?[0].position, [6., 2., 6.]);
    let error = denied.step(6, &ACTORS).unwrap_err();
    assert!(
        error.to_string().contains("position reads are denied"),
        "{error:#}"
    );
    assert_eq!(second.step(7, &ACTORS)?[0].position, [6., 1., 7.]);
    Ok(())
}

#[test]
fn rejected_writes_discard_the_batch_and_fault_the_instance() -> Result<()> {
    let forbidden = [
        (
            "(call $move (i32.const 77) (f32.const 0) (f32.const 0) (f32.const 0))",
            "unknown Wasm actor 77",
        ),
        (
            "(call $move (i32.const -1) (f32.const 0) (f32.const 0) (f32.const 0))",
            "cannot move",
        ),
        (
            "(call $move (i32.const 1) (f32.const nan) (f32.const 0) (f32.const 0))",
            "invalid Wasm move position",
        ),
        (
            "(call $move (i32.const 1) (f32.const 101) (f32.const 0) (f32.const 0))",
            "invalid Wasm move position",
        ),
        (MOVE_ONE, "duplicate Wasm move"),
    ];
    for (command, diagnostic) in forbidden {
        let mut plugin = Plugin::new(
            &fixture(MOVE_IMPORT, &format!("{MOVE_ONE} {command}")),
            MOVES,
        )?;
        let error = plugin.step(1, &ACTORS).unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error:#}");
        assert!(plugin.store.data().commands.is_empty());
        assert!(plugin.store.data().actors.is_empty());
        assert!(
            plugin
                .step(2, &ACTORS)
                .unwrap_err()
                .to_string()
                .contains("instance faulted")
        );
    }

    let mut unprivileged = Plugin::new(&fixture(MOVE_IMPORT, MOVE_ONE), Capabilities::default())?;
    let error = unprivileged.step(1, &ACTORS).unwrap_err();
    assert!(
        error.to_string().contains("actor moves are denied"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn wasm_ui_widget_writes_are_staged_with_moves_and_variables() -> Result<()> {
    use zeph_gameplay::{UiWidgetPatch, UiWidgetState};

    let imports = format!(
        r#"{MOVE_IMPORT}
        (import "zeph_gameplay_v1" "write_integer" (func $write_score (param i32 i32 i32)))
        (import "zeph_ui_v1" "read_visible" (func $read_visible (param i32 i32) (result i32)))
        (import "zeph_ui_v1" "read_enabled" (func $read_enabled (param i32 i32) (result i32)))
        (import "zeph_ui_v1" "write_visible" (func $write_visible (param i32 i32 i32)))
        (import "zeph_ui_v1" "write_enabled" (func $write_enabled (param i32 i32 i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "start-button")
        (data (i32.const 16) "missing")
        (data (i32.const 32) "score")"#,
    );
    let body = format!(
        r#"
        (if (i32.ne (call $read_visible (i32.const 0) (i32.const 12)) (i32.const 1)) (then unreachable))
        (if (i32.ne (call $read_enabled (i32.const 0) (i32.const 12)) (i32.const 0)) (then unreachable))
        (if (i32.ne (call $read_enabled (i32.const 16) (i32.const 7)) (i32.const -1)) (then unreachable))
        {MOVE_ONE}
        (call $write_score (i32.const 32) (i32.const 5) (i32.const 4))
        (call $write_visible (i32.const 0) (i32.const 12) (i32.const 0))
        (call $write_enabled (i32.const 0) (i32.const 12) (i32.const 1))
        (if (i32.ne (call $read_visible (i32.const 0) (i32.const 12)) (i32.const 0)) (then unreachable))
        (if (i32.ne (call $read_enabled (i32.const 0) (i32.const 12)) (i32.const 1)) (then unreachable))
        (if (i64.eq (local.get 0) (i64.const 2))
            (then (call $write_enabled (i32.const 16) (i32.const 7) (i32.const 0))))
        (if (i64.eq (local.get 0) (i64.const 3))
            (then (call $write_enabled (i32.const 0) (i32.const 12) (i32.const 2))))
        (if (i64.eq (local.get 0) (i64.const 4))
            (then (drop (call $read_visible (i32.const -1) (i32.const 12)))))
        "#,
    );
    let module = PluginEngine::new()?.compile(&fixture(&imports, &body))?;
    let original_ui = UiWidgetStates::from([(
        "start-button".into(),
        UiWidgetState {
            visible: true,
            enabled: false,
        },
    )]);
    let original_values = BTreeMap::from([("score".into(), GameplayValue::Integer(3))]);
    let mut ui = original_ui.clone();
    let mut values = original_values.clone();

    let mut plugin = module.instantiate(MOVES)?;
    let (moves, writes, patches) =
        plugin.step_with_gameplay_ui(1, &ACTORS, &mut values, &mut ui)?;
    assert_eq!(
        moves,
        [Command {
            id: 1,
            position: [2., 3., 4.]
        }]
    );
    assert_eq!(writes["score"].integer(), Some(4));
    assert_eq!(
        patches["start-button"],
        UiWidgetPatch {
            visible: Some(false),
            enabled: Some(true),
        }
    );
    assert_eq!(ui, original_ui);
    assert_eq!(values, original_values);

    for (tick, diagnostic) in [
        (2, "unknown Wasm UI widget"),
        (3, "Wasm UI widget state must be 0 or 1"),
        (4, "invalid Wasm UI widget name pointer"),
    ] {
        let mut plugin = module.instantiate(MOVES)?;
        let error = plugin
            .step_with_gameplay_ui(tick, &ACTORS, &mut values, &mut ui)
            .unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error:#}");
        assert_eq!(ui, original_ui);
        assert_eq!(values, original_values);
        assert!(plugin.store.data().commands.is_empty());
        assert!(plugin.store.data().gameplay_writes.is_empty());
        assert!(plugin.store.data().ui_writes.is_empty());
    }
    let mut detached = module.instantiate(MOVES)?;
    let error = detached.step(1, &ACTORS).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("require an attached scene script")
    );
    Ok(())
}

#[test]
fn wasm_ui_activation_events_are_ordered_and_update_scoped() -> Result<()> {
    let bytes = fixture(
        r#"
        (import "zeph_ui_v1" "event_count" (func $count (result i32)))
        (import "zeph_ui_v1" "read_event_name" (func $name (param i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        "#,
        r#"
        (if (i64.eq (local.get 0) (i64.const 2)) (then
            (if (i32.ne (call $count) (i32.const 0)) (then unreachable))
            (return)))
        (if (i32.ne (call $count) (i32.const 2)) (then unreachable))
        (if (i32.ne (call $name (i32.const -1) (i32.const -1) (i32.const 20)) (i32.const -1)) (then unreachable))
        (if (i32.ne (call $name (i32.const 0) (i32.const -1) (i32.const 0)) (i32.const 2)) (then unreachable))
        (if (i32.ne (call $name (i32.const 1) (i32.const 0) (i32.const 3)) (i32.const 4)) (then unreachable))
        (if (i32.ne (i32.load (i32.const 0)) (i32.const 0)) (then unreachable))
        (if (i32.ne (call $name (i32.const 0) (i32.const 0) (i32.const 2)) (i32.const 2)) (then unreachable))
        (if (i32.ne (i32.load (i32.const 0)) (i32.const 0x6f67)) (then unreachable))
        (if (i32.ne (call $name (i32.const 1) (i32.const 4) (i32.const 4)) (i32.const 4)) (then unreachable))
        (if (i32.ne (i32.load (i32.const 4)) (i32.const 0x6b636162)) (then unreachable))
        (if (i64.eq (local.get 0) (i64.const 3)) (then
            (drop (call $name (i32.const 1) (i32.const -1) (i32.const 4)))))
        "#,
    );
    let module = PluginEngine::new()?.compile(&bytes)?;
    let events = [
        UiActivation { name: "go".into() },
        UiActivation {
            name: "back".into(),
        },
    ];
    let mut values = BTreeMap::new();
    let mut ui = UiWidgetStates::new();
    let mut plugin = module.instantiate(Capabilities::default())?;
    plugin.step_with_ui_events(1, &[], &mut values, &mut ui, &events)?;
    assert!(plugin.store.data().ui_events.is_empty());
    plugin.step_with_gameplay_ui(2, &[], &mut values, &mut ui)?;
    let mut plugin = module.instantiate(Capabilities::default())?;
    let error = plugin
        .step_with_ui_events(3, &[], &mut values, &mut ui, &events)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("UI event name output is out of bounds")
    );
    assert!(plugin.store.data().ui_events.is_empty());
    let mut detached = module.instantiate(Capabilities::default())?;
    let error = detached.step(1, &[]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("require an attached scene script")
    );
    Ok(())
}

#[test]
fn malformed_inputs_do_not_execute_the_guest() -> Result<()> {
    let mut plugin = Plugin::new(&fixture(MOVE_IMPORT, MOVE_ONE), MOVES)?;
    assert!(plugin.step(u64::MAX, &ACTORS).is_err());
    assert!(plugin.step(0, &[ACTORS[0]; MAX_ACTORS + 1]).is_err());
    assert!(plugin.step(0, &[ACTORS[0]; 2]).is_err());
    assert!(
        plugin
            .step(
                0,
                &[Actor {
                    position: [f32::INFINITY, 0., 0.],
                    ..ACTORS[0]
                }]
            )
            .is_err()
    );
    assert_eq!(plugin.step(0, &ACTORS)?[0].position, [2., 3., 4.]);
    Ok(())
}

#[test]
fn unknown_namespaces_and_wrong_abi_are_rejected() -> Result<()> {
    let engine = PluginEngine::new()?;
    for import in [
        r#"(import "wasi_snapshot_preview1" "fd_write" (func))"#,
        r#"(import "zeph_v1" "move_actor" (func (param i32)))"#,
        r#"(import "zeph_v1" "actor_count" (memory 1))"#,
    ] {
        assert!(engine.compile(&fixture(import, "")).is_err());
    }
    for exports in [
        r#"(func (export "abi_version") (result i32) i32.const 2)
           (func (export "update") (param i64))"#,
        r#"(func (export "abi_version") (result i32) i32.const 1)
           (func (export "update") (param i32))"#,
    ] {
        assert!(
            engine
                .compile(&binary(&format!("(module {exports})")))?
                .instantiate(MOVES)
                .is_err()
        );
    }
    assert!(engine.compile(b"not wasm").is_err());
    assert!(engine.compile(&vec![0; MAX_WASM_PLUGIN_BYTES + 1]).is_err());
    Ok(())
}

#[test]
fn start_and_version_are_metered_and_have_no_world_access() -> Result<()> {
    let engine = PluginEngine::new()?;
    let bytes = fixture(
        &format!(r#"{MOVE_IMPORT} (func $start {MOVE_ONE}) (start $start)"#),
        "",
    );
    let error = engine.compile(&bytes)?.instantiate(MOVES).err().unwrap();
    assert!(
        error.to_string().contains("only during update"),
        "{error:#}"
    );
    for bytes in [
        fixture("(func $start (loop $spin (br $spin))) (start $start)", ""),
        binary(
            r#"(module
            (func (export "abi_version") (result i32) (loop $spin (br $spin)) i32.const 1)
            (func (export "update") (param i64)))"#,
        ),
    ] {
        let error = engine.compile(&bytes)?.instantiate(MOVES).err().unwrap();
        assert!(error.to_string().contains("fuel"), "{error:#}");
    }
    Ok(())
}

#[test]
fn bounds_enforce_memory_and_update_budget() -> Result<()> {
    let engine = PluginEngine::new()?;
    let large = engine.compile(&fixture("(memory 33)", ""))?;
    let error = large.instantiate(MOVES).err().unwrap();
    assert!(error.to_string().contains("memory"), "{error:#}");
    let grow = engine.compile(&fixture(
        "(memory 1)",
        "(drop (memory.grow (i32.const 32)))",
    ))?;
    assert!(grow.instantiate(MOVES)?.step(1, &[]).is_err());
    let mut spin = Plugin::new(
        &fixture(MOVE_IMPORT, &format!("{MOVE_ONE} (loop $spin (br $spin))")),
        MOVES,
    )?;
    let error = spin.step(1, &ACTORS).unwrap_err();
    assert!(error.to_string().contains("fuel"), "{error:#}");
    assert!(spin.store.data().commands.is_empty());
    assert!(spin.step(1, &ACTORS).is_err());
    Ok(())
}

#[test]
fn compiled_showcase_asset_matches_its_source() -> Result<()> {
    const SOURCE: &str = include_str!("../../../projects/showcase/source/shuttle.wat");
    const BYTES: &[u8] = include_bytes!("../../../projects/showcase/assets/plugin/shuttle.wasm");
    assert_eq!(binary(SOURCE), BYTES);
    let mut plugin = Plugin::new(BYTES, MOVES)?;
    let actors = [
        ACTORS[0],
        Actor { id: 2, ..ACTORS[0] },
        Actor { id: 3, ..ACTORS[0] },
    ];
    let commands = plugin.step(30, &actors)?;
    assert_eq!(
        commands[0],
        Command {
            id: 1,
            position: [0., 0.375, -0.875]
        }
    );
    assert_eq!(
        commands[1],
        Command {
            id: 2,
            position: [1.875, 0.375, 0.]
        }
    );
    assert_eq!(
        commands[2],
        Command {
            id: 3,
            position: [0., 0.375, 0.875]
        }
    );
    Ok(())
}
