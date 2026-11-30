use super::*;

const IMPORTS: &str = r#"
    (import "zeph_catalog_v1" "read_item" (func $item (param i32 i32 i32 i32) (result i32)))
    (import "zeph_catalog_v1" "read_quest" (func $quest (param i32 i32 i32 i32) (result i32)))
    (import "zeph_catalog_v1" "read_dialogue" (func $dialogue (param i32 i32 i32 i32) (result i32)))
    (memory (export "memory") 1)
    (data (i32.const 0) "fuseqline")
    (data (i32.const 16) "missing")
    (data (i32.const 32) "BAD")
    (data (i32.const 64) "?")
    (func $assert_eq (param i32 i32)
        (if (i32.ne (local.get 0) (local.get 1)) (then unreachable)))"#;

fn catalog() -> GameplayCatalog {
    serde_json::from_str(
        r#"{
            "items":{"fuse":{"name":"Füse"}},
            "quests":{"q":{"title":"Q","objective":"Fix","required_item":"fuse","dialogue":"line"}},
            "dialogues":{"line":{"speaker":"Ada","text":"Hello","next":"line"}}
        }"#,
    )
    .unwrap()
}

#[test]
fn catalog_reads_utf8_and_links_without_copying_into_short_buffers() -> Result<()> {
    let module = PluginEngine::new()?.compile(&fixture(
        IMPORTS,
        r#"(call $assert_eq (call $item (i32.const 16) (i32.const 7) (i32.const -1) (i32.const -1)) (i32.const -1))
        (if (i64.eq (local.get 0) (i64.const 2)) (then
            (call $assert_eq (call $item (i32.const 0) (i32.const 4) (i32.const 64) (i32.const 9)) (i32.const -1))
            (return)))
        (call $assert_eq (call $item (i32.const 0) (i32.const 4) (i32.const 64) (i32.const 8)) (i32.const 9))
        (call $assert_eq (i32.load8_u (i32.const 64)) (i32.const 63))
        (call $assert_eq (call $item (i32.const 0) (i32.const 4) (i32.const 64) (i32.const 9)) (i32.const 9))
        (call $assert_eq (i32.load16_u (i32.const 64)) (i32.const 5))
        (call $assert_eq (i32.load16_u (i32.const 67)) (i32.const 0xbcc3))
        (call $assert_eq (i32.load16_u (i32.const 71)) (i32.const 0))
        (call $assert_eq (call $quest (i32.const 4) (i32.const 1) (i32.const 128) (i32.const 20)) (i32.const 20))
        (call $assert_eq (i32.load (i32.const 138)) (i32.const 0x65737566))
        (call $assert_eq (i32.load (i32.const 144)) (i32.const 0x656e696c))
        (call $assert_eq (call $dialogue (i32.const 5) (i32.const 4) (i32.const 256) (i32.const 18)) (i32.const 18))
        (call $assert_eq (i32.load (i32.const 270)) (i32.const 0x656e696c))"#,
    ))?;
    assert!(module.uses_gameplay_catalog());
    let mut plugin = module.instantiate(Capabilities::default())?;
    plugin.set_gameplay_catalog(Some(&catalog()));
    assert!(plugin.step(1, &[])?.is_empty());
    plugin.set_gameplay_catalog(None);
    assert!(plugin.step(2, &[])?.is_empty());
    Ok(())
}

#[test]
fn catalog_reads_ordered_dialogue_choices_with_the_legacy_dialogue_layout() -> Result<()> {
    let bytes = fixture(
        r#"(import "zeph_catalog_v1" "read_dialogue" (func $dialogue (param i32 i32 i32 i32) (result i32)))
        (import "zeph_catalog_v1" "read_dialogue_choice" (func $choice (param i32 i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "lineendmissing")
        (data (i32.const 64) "????????????????????")
        (data (i32.const 96) "????????????????????")
        (data (i32.const 128) "\04\00zeta\05\00Caf\c3\a9\04\00line?")
        (data (i32.const 160) "\05\00alpha\05\00Leave\03\00end?")
        (data (i32.const 192) "\03\00Ada\05\00Hello\04\00line??")
        (func $assert_eq (param i32 i32)
            (if (i32.ne (local.get 0) (local.get 1)) (then unreachable)))
        (func $assert_output (param $expected i32) (local $offset i32)
            (loop $compare
                (call $assert_eq
                    (i32.load (i32.add (i32.const 64) (local.get $offset)))
                    (i32.load (i32.add (local.get $expected) (local.get $offset))))
                (local.set $offset (i32.add (local.get $offset) (i32.const 4)))
                (br_if $compare (i32.lt_u (local.get $offset) (i32.const 20)))))"#,
        r#"(if (i64.eq (local.get 0) (i64.const 2)) (then
            (call $assert_eq (call $choice (i32.const 0) (i32.const 4) (i32.const 0) (i32.const -1) (i32.const -1)) (i32.const -1))
            (return)))
        (call $assert_eq (call $choice (i32.const 7) (i32.const 7) (i32.const 0) (i32.const 64) (i32.const 20)) (i32.const -1))
        (call $assert_eq (call $choice (i32.const 4) (i32.const 3) (i32.const 0) (i32.const 64) (i32.const 20)) (i32.const -1))
        (call $assert_eq (call $choice (i32.const 0) (i32.const 4) (i32.const 2) (i32.const 64) (i32.const 20)) (i32.const -1))
        (call $assert_eq (call $choice (i32.const 0) (i32.const 4) (i32.const -1) (i32.const 64) (i32.const 20)) (i32.const -1))
        (call $assert_output (i32.const 96))
        (call $assert_eq (call $choice (i32.const 0) (i32.const 4) (i32.const 0) (i32.const 64) (i32.const 18)) (i32.const 19))
        (call $assert_output (i32.const 96))
        (call $assert_eq (call $dialogue (i32.const 0) (i32.const 4) (i32.const 64) (i32.const 18)) (i32.const 18))
        (call $assert_output (i32.const 192))
        (call $assert_eq (call $choice (i32.const 0) (i32.const 4) (i32.const 0) (i32.const 64) (i32.const 19)) (i32.const 19))
        (call $assert_output (i32.const 128))
        (call $assert_eq (call $choice (i32.const 0) (i32.const 4) (i32.const 1) (i32.const 64) (i32.const 20)) (i32.const 19))
        (call $assert_output (i32.const 160))"#,
    );
    let catalog = serde_json::from_str(
        r#"{"dialogues":{
            "line":{"speaker":"Ada","text":"Hello","next":"line","choices":[
                {"id":"zeta","label":"Café","next":"line"},
                {"id":"alpha","label":"Leave","next":"end"}
            ]},
            "end":{"speaker":"Ada","text":"Goodbye"}
        }}"#,
    )
    .unwrap();
    let mut plugin = Plugin::new(&bytes, Capabilities::default())?;
    plugin.set_gameplay_catalog(Some(&catalog));
    assert!(plugin.step(1, &[])?.is_empty());
    plugin.set_gameplay_catalog(None);
    assert!(plugin.step(2, &[])?.is_empty());
    Ok(())
}

#[test]
fn catalog_reads_ordered_quest_stages_with_the_legacy_quest_layout() -> Result<()> {
    let bytes = fixture(
        r#"(import "zeph_catalog_v1" "read_quest" (func $quest (param i32 i32 i32 i32) (result i32)))
        (import "zeph_catalog_v1" "read_quest_stage" (func $stage (param i32 i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "qlegacymissing")
        (data (i32.const 64) "????????????????????????????")
        (data (i32.const 96) "????????????????????????????")
        (data (i32.const 128) "\04\00zeta\05\00Caf\c3\a9\04\00open\04\00fuse???")
        (data (i32.const 160) "\05\00alpha\05\00Leave\03\00end\00\00???????")
        (data (i32.const 192) "\01\00Q\03\00Fix\04\00fuse\04\00line????????")
        (func $assert_eq (param i32 i32)
            (if (i32.ne (local.get 0) (local.get 1)) (then unreachable)))
        (func $assert_output (param $expected i32) (local $offset i32)
            (loop $compare
                (call $assert_eq
                    (i32.load (i32.add (i32.const 64) (local.get $offset)))
                    (i32.load (i32.add (local.get $expected) (local.get $offset))))
                (local.set $offset (i32.add (local.get $offset) (i32.const 4)))
                (br_if $compare (i32.lt_u (local.get $offset) (i32.const 28)))))"#,
        r#"(if (i64.eq (local.get 0) (i64.const 2)) (then
            (call $assert_eq (call $stage (i32.const 0) (i32.const 1) (i32.const 0) (i32.const -1) (i32.const -1)) (i32.const -1))
            (return)))
        (call $assert_eq (call $stage (i32.const 7) (i32.const 7) (i32.const 0) (i32.const 64) (i32.const 28)) (i32.const -1))
        (call $assert_eq (call $stage (i32.const 1) (i32.const 6) (i32.const 0) (i32.const 64) (i32.const 28)) (i32.const -1))
        (call $assert_eq (call $stage (i32.const 0) (i32.const 1) (i32.const 2) (i32.const 64) (i32.const 28)) (i32.const -1))
        (call $assert_eq (call $stage (i32.const 0) (i32.const 1) (i32.const -1) (i32.const 64) (i32.const 28)) (i32.const -1))
        (call $assert_output (i32.const 96))
        (call $assert_eq (call $stage (i32.const 0) (i32.const 1) (i32.const 0) (i32.const 64) (i32.const 24)) (i32.const 25))
        (call $assert_output (i32.const 96))
        (call $assert_eq (call $quest (i32.const 0) (i32.const 1) (i32.const 64) (i32.const 20)) (i32.const 20))
        (call $assert_output (i32.const 192))
        (call $assert_eq (call $stage (i32.const 0) (i32.const 1) (i32.const 0) (i32.const 64) (i32.const 25)) (i32.const 25))
        (call $assert_output (i32.const 128))
        (memory.fill (i32.const 64) (i32.const 63) (i32.const 28))
        (call $assert_eq (call $stage (i32.const 0) (i32.const 1) (i32.const 1) (i32.const 64) (i32.const 28)) (i32.const 21))
        (call $assert_output (i32.const 160))"#,
    );
    let catalog = serde_json::from_str(
        r#"{
            "items":{"fuse":{"name":"Fuse"}},
            "quests":{
                "q":{"title":"Q","objective":"Fix","required_item":"fuse","dialogue":"line","stages":[
                    {"id":"zeta","objective":"Café","signal":"open","required_item":"fuse"},
                    {"id":"alpha","objective":"Leave","signal":"end"}
                ]},
                "legacy":{"title":"Legacy","objective":"Wait"}
            },
            "dialogues":{"line":{"speaker":"Ada","text":"Hello"}}
        }"#,
    )
    .unwrap();
    let mut plugin = Plugin::new(&bytes, Capabilities::default())?;
    plugin.set_gameplay_catalog(Some(&catalog));
    assert!(plugin.step(1, &[])?.is_empty());
    plugin.set_gameplay_catalog(None);
    assert!(plugin.step(2, &[])?.is_empty());
    Ok(())
}

#[test]
fn catalog_rejects_malformed_ids_and_out_of_bounds_writes() -> Result<()> {
    for (ptr, len, out, reason) in [
        (32, 3, 64, "catalog ID pointer or contents"),
        (65535, 4, 64, "catalog ID pointer or contents"),
        (0, 4, 65535, "catalog output is out of bounds"),
    ] {
        let bytes = fixture(
            IMPORTS,
            &format!(
                "(drop (call $item (i32.const {ptr}) (i32.const {len}) (i32.const {out}) (i32.const 9)))"
            ),
        );
        let mut plugin = Plugin::new(&bytes, Capabilities::default())?;
        plugin.set_gameplay_catalog(Some(&catalog()));
        let error = plugin.step(1, &[]).unwrap_err();
        assert!(format!("{error:#}").contains(reason), "{error:#}");
    }
    Ok(())
}
