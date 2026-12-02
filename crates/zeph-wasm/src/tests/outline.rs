use super::*;

#[test]
fn wasm_outline_is_update_only_even_without_an_attached_style() -> Result<()> {
    let engine = PluginEngine::new()?;
    for (import, call) in [
        (
            r#"(import "zeph_outline_v1" "read" (func $outline (param i32) (result i32)))"#,
            "(call $outline (i32.const 0))",
        ),
        (
            r#"(import "zeph_outline_v1" "write" (func $outline (param i32 f32 f32 f32 f32) (result i32)))"#,
            "(call $outline (i32.const 1) (f32.const 3) (f32.const 1) (f32.const 0) (f32.const 0))",
        ),
    ] {
        let bytes = binary(&format!(
            r#"(module {import}
                (func $start (drop {call}))
                (start $start)
                (func (export "abi_version") (result i32) i32.const 1)
                (func (export "update") (param i64)))"#
        ));
        let result = engine.compile(&bytes)?.instantiate(Capabilities::default());
        let Err(error) = result else {
            panic!("start accessed outline settings");
        };
        assert!(
            error.to_string().contains("available only during update"),
            "{error:#}"
        );
    }
    Ok(())
}

#[test]
fn wasm_outline_guest_memory_trap_does_not_commit_a_prior_write() -> Result<()> {
    let bytes = fixture(
        r#"(import "zeph_outline_v1" "read" (func $read (param i32) (result i32)))
           (import "zeph_outline_v1" "write" (func $write (param i32 f32 f32 f32 f32) (result i32)))
           (memory (export "memory") 1)"#,
        r#"(drop (call $write (i32.const 5) (f32.const 8) (f32.const 1) (f32.const 0) (f32.const 0)))
           (drop (call $read (i32.const 65517)))"#,
    );
    let mut guest = Plugin::new(&bytes, Capabilities::default())?;
    let original = OutlineStyle {
        enabled: false,
        width: 1.0,
        color: [0.0, 0.5, 1.0],
        pixelated: true,
        on_hover: false,
    };
    let mut current = original;
    let result = guest.step_with_scene(
        1,
        &[],
        SceneStep {
            outline: Some(&mut current),
            ..Default::default()
        },
    );
    let error = result.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("outline output is out of bounds")
    );
    assert_eq!(current, original);
    assert!(guest.step(2, &[]).is_err());
    Ok(())
}
