use super::*;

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
