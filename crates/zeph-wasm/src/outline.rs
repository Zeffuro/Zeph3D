use wasmtime::{Caller, Linker, Result, ensure, format_err};
use zeph_gameplay::OutlineStyle;

use super::{
    Host,
    imports::{active, exported_memory},
};

pub(super) const NAMESPACE: &str = "zeph_outline_v1";

const ENABLED: u32 = 1;
const PIXELATED: u32 = 2;
const ON_HOVER: u32 = 4;

pub(super) fn link(linker: &mut Linker<Host>) -> Result<()> {
    linker.func_wrap(NAMESPACE, "read", read)?;
    linker.func_wrap(NAMESPACE, "write", write)?;
    Ok(())
}

fn read(mut caller: Caller<'_, Host>, ptr: u32) -> Result<u32> {
    let Some(style) = active(&caller)?.outline else {
        return Ok(0);
    };
    let flags = u32::from(style.enabled)
        | (u32::from(style.pixelated) << 1)
        | (u32::from(style.on_hover) << 2);
    let [r, g, b] = style.color;
    let words = [
        flags,
        style.width.to_bits(),
        r.to_bits(),
        g.to_bits(),
        b.to_bits(),
    ];
    let mut bytes = [0; 20];
    for (dst, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        dst.copy_from_slice(&word.to_le_bytes());
    }
    let memory = exported_memory(&mut caller)
        .ok_or_else(|| format_err!("Wasm outline read requires exported memory"))?;
    memory
        .write(&mut caller, ptr as usize, &bytes)
        .map_err(|_| format_err!("Wasm outline output is out of bounds"))?;
    Ok(1)
}

fn write(
    mut caller: Caller<'_, Host>,
    flags: u32,
    width: f32,
    r: f32,
    g: f32,
    b: f32,
) -> Result<u32> {
    if active(&caller)?.outline.is_none() || flags & !(ENABLED | PIXELATED | ON_HOVER) != 0 {
        return Ok(0);
    }
    let style = OutlineStyle {
        enabled: flags & ENABLED != 0,
        width,
        color: [r, g, b],
        pixelated: flags & PIXELATED != 0,
        on_hover: flags & ON_HOVER != 0,
    };
    if !style.is_valid() {
        return Ok(0);
    }
    let host = caller.data_mut();
    ensure!(
        !host.entity_property_writes.outline,
        "Wasm update mixed legacy outline and entity outline property writes"
    );
    host.outline = Some(style);
    host.legacy_outline_written = true;
    Ok(1)
}
