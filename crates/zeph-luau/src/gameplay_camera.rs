use mlua::{Lua, Table, Value};
use zeph_gameplay::character::MAX_CAMERA_SHOT_TICKS;

use crate::{Error, gameplay::plain_table, vm_error};

const DEFAULT_HOLD_TICKS: u16 = 120;
const DEFAULT_RETURN_TICKS: u16 = 45;

pub struct CameraInput<'a> {
    pub views: &'a [String],
    pub has_target: &'a dyn Fn(&str) -> bool,
    pub active: bool,
    pub scripted: bool,
    pub can_request: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CameraCommand {
    Play {
        view: String,
        hold_ticks: u16,
        return_ticks: u16,
        face: Option<String>,
    },
    Return,
}

pub(super) fn snapshot(lua: &Lua, camera: &CameraInput<'_>) -> mlua::Result<Table> {
    let table = lua.create_table_with_capacity(0, 3)?;
    table.raw_set("active", camera.active)?;
    table.raw_set("scripted", camera.scripted)?;
    table.raw_set("can_request", camera.can_request)?;
    table.set_readonly(true);
    Ok(table)
}

pub(super) fn decode(
    value: Value,
    camera: Option<&CameraInput<'_>>,
) -> Result<CameraCommand, Error> {
    let camera = camera.ok_or(Error::InvalidBatch("camera requests are unavailable"))?;
    if !camera.can_request {
        return Err(Error::InvalidBatch(
            "camera requests are disabled for this update",
        ));
    }

    let table = plain_table(value)?;
    let play = match field(&table, "action")? {
        Value::String(action) if action.as_bytes().as_ref() == b"play" => true,
        Value::String(action) if action.as_bytes().as_ref() == b"return" => false,
        _ => {
            return Err(Error::InvalidBatch(
                "expected camera action 'play' or 'return'",
            ));
        }
    };
    for pair in table.pairs::<Value, Value>() {
        let (Value::String(key), _) =
            pair.map_err(|error| vm_error("read camera request", error))?
        else {
            return Err(Error::InvalidBatch("expected a named camera request field"));
        };
        match key.as_bytes().as_ref() {
            b"action" => (),
            b"view" | b"hold_ticks" | b"return_ticks" | b"face" if play => (),
            _ => return Err(Error::InvalidBatch("unknown camera request field")),
        }
    }

    if !play {
        if !camera.active || !camera.scripted {
            return Err(Error::InvalidBatch("no scripted camera shot is active"));
        }
        return Ok(CameraCommand::Return);
    }
    if camera.active {
        return Err(Error::InvalidBatch("a camera shot is already active"));
    }

    let view = name(field(&table, "view")?, "expected a camera view name")?;
    if !camera.views.contains(&view) {
        return Err(Error::InvalidBatch("unknown camera view"));
    }
    let hold_ticks = ticks(
        field(&table, "hold_ticks")?,
        1,
        DEFAULT_HOLD_TICKS,
        "camera hold_ticks must be a whole number from 1 through 600",
    )?;
    let return_ticks = ticks(
        field(&table, "return_ticks")?,
        0,
        DEFAULT_RETURN_TICKS,
        "camera return_ticks must be a whole number from 0 through 600",
    )?;
    let face = match field(&table, "face")? {
        Value::Nil => None,
        value => {
            let face = name(value, "expected a camera facing target name")?;
            if !(camera.has_target)(&face) {
                return Err(Error::InvalidBatch(
                    "unknown or ungranted camera facing target",
                ));
            }
            Some(face)
        }
    };
    Ok(CameraCommand::Play {
        view,
        hold_ticks,
        return_ticks,
        face,
    })
}

fn field(table: &Table, name: &str) -> Result<Value, Error> {
    table
        .raw_get(name)
        .map_err(|error| vm_error("read camera request", error))
}

fn name(value: Value, reason: &'static str) -> Result<String, Error> {
    let Value::String(value) = value else {
        return Err(Error::InvalidBatch(reason));
    };
    if !(1..=64).contains(&value.as_bytes().as_ref().len()) {
        return Err(Error::InvalidBatch(reason));
    }
    value
        .to_str()
        .map(|value| value.to_string())
        .map_err(|_| Error::InvalidBatch(reason))
}

fn ticks(value: Value, min: u16, default: u16, reason: &'static str) -> Result<u16, Error> {
    let value = match value {
        Value::Nil => return Ok(default),
        Value::Integer(value) => value as f64,
        Value::Number(value) => value,
        _ => return Err(Error::InvalidBatch(reason)),
    };
    if value.fract() == 0.0 && (f64::from(min)..=f64::from(MAX_CAMERA_SHOT_TICKS)).contains(&value)
    {
        Ok(value as u16)
    } else {
        Err(Error::InvalidBatch(reason))
    }
}

#[cfg(test)]
mod tests;
