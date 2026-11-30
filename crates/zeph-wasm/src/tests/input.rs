use super::*;

const INPUT_IMPORT: &str =
    r#"(import "zeph_input_v1" "action_state" (func $action (param i32 i32 i32) (result i32)))"#;

fn input_frame() -> Result<InputFrame> {
    Ok(serde_json::from_value(serde_json::json!({
        "context": "gameplay",
        "players": [
            {"held": [{"named": "dash"}], "pressed": [{"named": "dash"}], "released": []},
            {"held": [], "pressed": [{"named": "dash"}], "released": [{"named": "dash"}]},
            {"held": ["jump"], "pressed": [], "released": []},
            {"held": [{"named": "dash"}], "pressed": [{"named": "dash"}],
             "released": [{"named": "dash"}, {"named": "a".repeat(64)}]},
        ],
    }))?)
}

#[test]
fn wasm_action_input_reads_named_and_builtin_bits_by_player() -> Result<()> {
    let imports = format!(
        r#"{INPUT_IMPORT}
        (memory (export "memory") 1)
        (data (i32.const 0) "dash")
        (data (i32.const 8) "jump")
        (data (i32.const 16) "missing")
        (func $expect (param $player i32) (param $ptr i32) (param $len i32) (param $bits i32)
            (if (i32.ne (call $action (local.get $player) (local.get $ptr) (local.get $len))
                        (local.get $bits)) (then unreachable)))"#,
    );
    let bytes = fixture(
        &imports,
        r#"
        (if (i64.ne (local.get 0) (i64.const 1)) (then
            (call $expect (i32.const 1) (i32.const 0) (i32.const 4) (i32.const 0))
            (return)))
        (call $expect (i32.const 1) (i32.const 0) (i32.const 4) (i32.const 3))
        (call $expect (i32.const 2) (i32.const 0) (i32.const 4) (i32.const 6))
        (call $expect (i32.const 3) (i32.const 0) (i32.const 4) (i32.const 0))
        (call $expect (i32.const 4) (i32.const 0) (i32.const 4) (i32.const 7))
        (call $expect (i32.const 1) (i32.const 8) (i32.const 4) (i32.const 0))
        (call $expect (i32.const 3) (i32.const 8) (i32.const 4) (i32.const 1))
        (call $expect (i32.const 4) (i32.const 16) (i32.const 7) (i32.const 0))
        (memory.fill (i32.const 65472) (i32.const 97) (i32.const 64))
        (call $expect (i32.const 4) (i32.const 65472) (i32.const 64) (i32.const 4))
        "#,
    );
    let engine = PluginEngine::new()?;
    let module = engine.compile(&bytes)?;
    assert!(module.uses_action_input());
    assert!(!engine.compile(&fixture("", ""))?.uses_action_input());
    let original = input_frame()?;
    let mut frame = original.clone();
    let mut plugin = module.instantiate(Capabilities::default())?;
    let mut values = BTreeMap::new();
    let mut ui = UiWidgetStates::new();
    plugin.step_with_scene_input(1, &[], &mut values, &mut ui, &[], Some(&mut frame))?;
    assert_eq!(frame, original);
    assert!(plugin.store.data().input.is_none());
    frame.context = zeph_input::Context::Menu;
    plugin.step_with_scene_input(2, &[], &mut values, &mut ui, &[], Some(&mut frame))?;
    plugin.step(2, &[])?;
    module.instantiate(Capabilities::default())?.step(2, &[])?;
    Ok(())
}

#[test]
fn wasm_action_input_traps_on_invalid_arguments_and_restores_frame() -> Result<()> {
    let original = input_frame()?;
    let mut frame = original.clone();
    let mut values = BTreeMap::new();
    let mut ui = UiWidgetStates::new();
    let imports = format!(
        r#"{INPUT_IMPORT} {MOVE_IMPORT}
        (memory (export "memory") 1)
        (data (i32.const 0) "dash")
        (data (i32.const 8) "Bad")
        (data (i32.const 16) "\ff")"#,
    );
    for (player, ptr, len, diagnostic) in [
        (0, 0, 4, "input player must be 1 through 4"),
        (5, 0, 4, "input player must be 1 through 4"),
        (1, 0, 0, "action name length"),
        (1, 0, 65, "action name length"),
        (1, 0, -1, "action name length"),
        (1, -1, 4, "action name is out of bounds"),
        (1, 65535, 4, "action name is out of bounds"),
        (1, 8, 3, "name must start with a lowercase letter"),
        (1, 16, 1, "action name must be valid UTF-8"),
    ] {
        let body = format!(
            "{MOVE_ONE} (drop (call $action (i32.const {player}) (i32.const {ptr}) (i32.const {len})))",
        );
        let mut plugin = Plugin::new(&fixture(&imports, &body), MOVES)?;
        let error = plugin
            .step_with_scene_input(1, &ACTORS, &mut values, &mut ui, &[], Some(&mut frame))
            .unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error:#}");
        assert_eq!(frame, original);
        assert!(plugin.store.data().input.is_none());
        assert!(plugin.store.data().commands.is_empty());
        assert!(
            plugin
                .step(2, &ACTORS)
                .unwrap_err()
                .to_string()
                .contains("instance faulted")
        );
    }
    let mut plugin = Plugin::new(
        &fixture(
            INPUT_IMPORT,
            "(drop (call $action (i32.const 1) (i32.const 0) (i32.const 4)))",
        ),
        Capabilities::default(),
    )?;
    let error = plugin.step(1, &[]).unwrap_err();
    assert!(
        error.to_string().contains("require exported memory"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn wasm_action_input_import_is_update_scoped_and_versioned() -> Result<()> {
    let engine = PluginEngine::new()?;
    const CALL: &str = "(call $action (i32.const 1) (i32.const 0) (i32.const 4))";
    for bytes in [
        fixture(
            &format!("{INPUT_IMPORT} (func $start (drop {CALL})) (start $start)"),
            "",
        ),
        binary(&format!(
            r#"(module {INPUT_IMPORT}
            (func (export "abi_version") (result i32) {CALL})
            (func (export "update") (param i64)))"#
        )),
    ] {
        let error = engine
            .compile(&bytes)?
            .instantiate(Capabilities::default())
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("only during update"),
            "{error:#}"
        );
    }
    for import in [
        INPUT_IMPORT.replace("zeph_input_v1", "zeph_input_v2"),
        INPUT_IMPORT.replace("action_state", "read_action"),
        INPUT_IMPORT.replace("param i32 i32 i32", "param i64 i32 i32"),
    ] {
        assert!(engine.compile(&fixture(&import, "")).is_err());
    }
    Ok(())
}
