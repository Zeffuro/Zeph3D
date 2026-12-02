use mlua::{Lua, Table, Value};
use zeph_gameplay::OutlineStyle;

use crate::{Error, gameplay::plain_table, vm_error};

pub(super) fn snapshot(lua: &Lua, style: OutlineStyle) -> mlua::Result<Table> {
    let color = lua.create_table_with_capacity(0, 3)?;
    for (name, value) in ["r", "g", "b"].into_iter().zip(style.color) {
        color.raw_set(name, value)?;
    }
    color.set_readonly(true);
    let table = lua.create_table_with_capacity(0, 5)?;
    table.raw_set("color", color)?;
    table.raw_set("width", style.width)?;
    table.raw_set("enabled", style.enabled)?;
    table.raw_set("pixelated", style.pixelated)?;
    table.raw_set("on_hover", style.on_hover)?;
    table.set_readonly(true);
    Ok(table)
}

pub(super) fn decode(value: Value, current: Option<OutlineStyle>) -> Result<OutlineStyle, Error> {
    let mut style = current.ok_or(Error::InvalidBatch(
        "this entity has no supported Outline component",
    ))?;
    for pair in plain_table(value)?.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| vm_error("read outline", e))?;
        let Value::String(key) = key else {
            return Err(Error::InvalidBatch("expected a named outline field"));
        };
        match (key.as_bytes().as_ref(), value) {
            (b"enabled", Value::Boolean(v)) => style.enabled = v,
            (b"on_hover", Value::Boolean(v)) => style.on_hover = v,
            (b"pixelated", Value::Boolean(v)) => style.pixelated = v,
            (b"width", v) => style.width = number(v)?,
            (b"color", v) => style.color = rgb(v)?,
            _ => {
                return Err(Error::InvalidBatch(
                    "unknown outline field or invalid field type",
                ));
            }
        }
    }
    if !style.is_valid() {
        return Err(Error::InvalidBatch(
            "outline width must be 1–8 and linear RGB must be 0–1",
        ));
    }
    Ok(style)
}

fn number(value: Value) -> Result<f32, Error> {
    match value {
        Value::Number(v) => Ok(v as f32),
        Value::Integer(v) => Ok(v as f32),
        _ => Err(Error::InvalidBatch("expected an outline number")),
    }
}

fn rgb(value: Value) -> Result<[f32; 3], Error> {
    let mut channels = [None; 3];
    for pair in plain_table(value)?.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| vm_error("read outline color", e))?;
        let index = match key.as_string().map(|k| k.as_bytes()) {
            Some(k) if k.as_ref() == b"r" => 0,
            Some(k) if k.as_ref() == b"g" => 1,
            Some(k) if k.as_ref() == b"b" => 2,
            _ => return Err(Error::InvalidBatch("outline color accepts r, g and b")),
        };
        channels[index] = Some(number(value)?);
    }
    match channels {
        [Some(r), Some(g), Some(b)] => Ok([r, g, b]),
        _ => Err(Error::InvalidBatch("outline color requires r, g and b")),
    }
}
