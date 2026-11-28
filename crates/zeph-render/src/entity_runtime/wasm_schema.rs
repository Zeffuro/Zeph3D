use anyhow::{Context, Result, ensure};
use zeph_asset::MAX_WASM_PLUGIN_BYTES;

use crate::script_properties::ScriptProperties;

const HEADER: &[u8] = b"\0asm\x01\0\0\0";
const SECTION_NAME: &[u8] = b"zeph.script.properties.v1";

pub fn pack_rust_script_properties(source: &str, wasm: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        section(wasm)?.is_none(),
        "compiled Wasm already contains a Zeph3D property schema"
    );
    let schema = ScriptProperties::parse_rust(source)?;
    if schema.fields().is_empty() {
        return Ok(wasm.to_vec());
    }
    let payload = schema.encode_rust()?;
    let mut name = Vec::new();
    write_length(&mut name, SECTION_NAME.len());
    name.extend_from_slice(SECTION_NAME);
    let mut result = wasm.to_vec();
    result.push(0);
    write_length(&mut result, name.len() + payload.len());
    result.extend_from_slice(&name);
    result.extend_from_slice(&payload);
    ensure!(
        result.len() <= MAX_WASM_PLUGIN_BYTES,
        "Wasm plugin with property schema exceeds the asset size limit"
    );
    Ok(result)
}

pub fn rust_script_properties(wasm: &[u8]) -> Result<ScriptProperties> {
    section(wasm)?.map_or_else(
        || Ok(ScriptProperties::default()),
        ScriptProperties::decode_rust,
    )
}

fn section(wasm: &[u8]) -> Result<Option<&[u8]>> {
    ensure!(
        wasm.len() <= MAX_WASM_PLUGIN_BYTES,
        "Wasm plugin exceeds the asset size limit"
    );
    let mut sections = wasm
        .strip_prefix(HEADER)
        .context("invalid core Wasm header")?;
    let mut schema = None;
    while let Some((&id, remaining)) = sections.split_first() {
        let mut rest = remaining;
        let mut body = take_block(&mut rest)?;
        sections = rest;
        if id == 0 && take_block(&mut body)? == SECTION_NAME {
            ensure!(
                schema.replace(body).is_none(),
                "Wasm plugin contains more than one Zeph3D property schema"
            );
        }
    }
    Ok(schema)
}

fn take_block<'a>(input: &mut &'a [u8]) -> Result<&'a [u8]> {
    let mut size = 0u32;
    for shift in (0..32).step_by(7) {
        let (&byte, rest) = input.split_first().context("missing Wasm section length")?;
        *input = rest;
        ensure!(shift != 28 || byte <= 15, "invalid Wasm section length");
        size |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            let (block, rest) = input
                .split_at_checked(size as usize)
                .context("truncated Wasm section")?;
            *input = rest;
            return Ok(block);
        }
    }
    unreachable!("validated fifth length byte terminates the integer")
}

fn write_length(bytes: &mut Vec<u8>, mut size: usize) {
    while size >= 128 {
        bytes.push((size & 0x7f) as u8 | 0x80);
        size >>= 7;
    }
    bytes.push(size as u8);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{components::ComponentValue, script_properties::ScriptValue};

    #[test]
    fn compiled_rust_metadata_is_bounded_and_round_trips_typed_defaults() -> Result<()> {
        let source = r#"//@property {"name":"count","type":"integer","default":16777217}
//@property {"name":"title","type":"string","default":"Café"}
//@property {"name":"offset","type":"vector3","default":[0,1.5,-2]}
"#;
        let packed = pack_rust_script_properties(source, HEADER)?;
        assert_eq!(
            pack_rust_script_properties("fn update() {}", HEADER)?,
            HEADER
        );
        let schema = rust_script_properties(&packed)?;
        let defaults: Vec<_> = schema
            .fields()
            .iter()
            .map(|field| field.default.clone())
            .collect();
        assert_eq!(
            defaults,
            [
                ComponentValue::Script(ScriptValue::Integer(16_777_217)),
                ComponentValue::Script(ScriptValue::String("Café".into())),
                ComponentValue::Script(ScriptValue::Vector3([0.0, 1.5, -2.0])),
            ]
        );
        assert!(pack_rust_script_properties(source, &packed).is_err());
        assert!(rust_script_properties(&packed[..packed.len() - 1]).is_err());
        let mut duplicate = packed.clone();
        duplicate.extend_from_slice(&packed[HEADER.len()..]);
        assert!(rust_script_properties(&duplicate).is_err());
        Ok(())
    }
}
