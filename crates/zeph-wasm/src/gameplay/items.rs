use wasmtime::{Caller, Linker, Result, format_err};
use zeph_gameplay::{GameplayItems, GameplayValue, MAX_GAMEPLAY_ITEMS_JSON_BYTES};

use super::{Host, NAMESPACE, name, range, scene_memory, stage, value};

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(
        NAMESPACE,
        "read_items",
        |mut caller: Caller<'_, Host>,
         ptr: u32,
         len: u32,
         out: u32,
         capacity: u32|
         -> Result<i32> {
            let memory = scene_memory(&mut caller)?;
            let (memory, host) = memory.data_and_store_mut(caller);
            let name = name(memory, ptr, len)?;
            let Some(GameplayValue::Items(items)) = value(host, name) else {
                return Ok(-1);
            };
            let encoded = serde_json::to_vec(items)?;
            if (capacity as usize) >= encoded.len() {
                let output = memory
                    .get_mut(range(out, encoded.len() as u32))
                    .ok_or_else(|| {
                        format_err!("Wasm gameplay item list output is out of bounds")
                    })?;
                output.copy_from_slice(&encoded);
            }
            Ok(encoded.len() as i32)
        },
    )?;
    linker.func_wrap(
        NAMESPACE,
        "write_items",
        |mut caller: Caller<'_, Host>, ptr: u32, len: u32, data: u32, size: u32| -> Result<()> {
            let memory = scene_memory(&mut caller)?;
            let (memory, host) = memory.data_and_store_mut(caller);
            let name = name(memory, ptr, len)?;
            let data = memory
                .get(range(data, size))
                .filter(|data| data.len() <= MAX_GAMEPLAY_ITEMS_JSON_BYTES)
                .ok_or_else(|| {
                    format_err!("Wasm item list input is out of bounds or exceeds 1 MiB")
                })?;
            let items = serde_json::from_slice::<GameplayItems>(data)
                .map_err(|error| format_err!("invalid Wasm gameplay item list: {error}"))?;
            stage(host, name, GameplayValue::Items(items))
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::{Capabilities, Plugin};

    use super::*;

    #[test]
    fn gameplay_items_roundtrip_and_invalid_wasm_write_is_atomic() -> anyhow::Result<()> {
        let initial: GameplayItems =
            serde_json::from_str(r#"{"items":[{"id":"key","label":"Key"}]}"#)?;
        let incoming =
            br#"{"items":[{"id":"torch","label":"Torch","icon":"texture/items/torch"}]}"#;
        let invalid = br#"{"items":[{"id":"torch","label":"A"},{"id":"torch","label":"B"}]}"#;
        let invalid_icon = br#"{"items":[{"id":"torch","label":"Torch","icon":"mesh/torch"}]}"#;
        let encode = |data: &[u8]| {
            data.iter()
                .map(|byte| format!("\\{byte:02x}"))
                .collect::<String>()
        };
        let bytes = wat::parse_str(format!(
            r#"(module
            (import "zeph_gameplay_v1" "read_items" (func $read (param i32 i32 i32 i32) (result i32)))
            (import "zeph_gameplay_v1" "write_items" (func $write (param i32 i32 i32 i32)))
            (memory (export "memory") 1)
            (data (i32.const 0) "game/inventory")
            (data (i32.const 64) "{}")
            (data (i32.const 256) "{}")
            (data (i32.const 512) "{}")
            (func (export "abi_version") (result i32) (i32.const 1))
            (func (export "update") (param $tick i64)
                (if (i32.ne (call $read (i32.const 0) (i32.const 14) (i32.const 64000) (i32.const 0)) (i32.const {})) (then unreachable))
                (call $write (i32.const 0) (i32.const 14) (i32.const 64) (i32.const {}))
                (if (i32.ne (call $read (i32.const 0) (i32.const 14) (i32.const 1024) (i32.const 1000)) (i32.const {})) (then unreachable))
                (call $write (i32.const 0) (i32.const 14) (i32.const 1024) (i32.const {}))
                (if (i64.eq (local.get $tick) (i64.const 2)) (then
                    (call $write (i32.const 0) (i32.const 14) (i32.const 256) (i32.const {}))))
                (if (i64.eq (local.get $tick) (i64.const 3)) (then
                    (call $write (i32.const 0) (i32.const 14) (i32.const 512) (i32.const {})))))
        )"#,
            encode(incoming),
            encode(invalid),
            encode(invalid_icon),
            serde_json::to_vec(&initial)?.len(),
            incoming.len(),
            incoming.len(),
            incoming.len(),
            invalid.len(),
            invalid_icon.len()
        ))?;
        let mut plugin = Plugin::new(&bytes, Capabilities::default())?;
        let mut values = BTreeMap::from([("game/inventory".into(), GameplayValue::Items(initial))]);
        let (_, writes) = plugin.step_with_gameplay(1, &[], &mut values)?;
        let GameplayValue::Items(items) = &writes["game/inventory"] else {
            unreachable!()
        };
        assert_eq!(items.as_slice()[0].id, "torch");
        assert_eq!(
            items.as_slice()[0].icon.as_deref(),
            Some("texture/items/torch")
        );
        let before = values.clone();
        let error = plugin.step_with_gameplay(2, &[], &mut values).unwrap_err();
        assert!(format!("{error:#}").contains("unique"), "{error:#}");
        assert_eq!(values, before);
        let mut plugin = Plugin::new(&bytes, Capabilities::default())?;
        let error = plugin.step_with_gameplay(3, &[], &mut values).unwrap_err();
        assert!(
            format!("{error:#}").contains("canonical texture asset ID"),
            "{error:#}"
        );
        assert_eq!(values, before);
        Ok(())
    }
}
