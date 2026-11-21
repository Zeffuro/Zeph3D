use std::collections::{HashMap, HashSet};

use mlua::{Table, Value};

use crate::{Command, Error, MAX_ACTORS, vm_error};

pub(super) fn valid_position(position: [f32; 3]) -> bool {
    position
        .into_iter()
        .all(|coordinate| (-100.0..=100.0).contains(&coordinate))
}

pub(super) fn decode(
    output: Value,
    grants: &HashMap<u32, bool>,
    can_move: bool,
    moved: &mut HashSet<u32>,
    commands: &mut Vec<Command>,
) -> Result<(), Error> {
    let Value::Table(output) = output else {
        return Err(Error::InvalidBatch("expected an array of commands"));
    };
    let len = dense_len(&output, MAX_ACTORS)?;
    for index in 1..=len {
        let Value::Table(row) = read(&output, index)? else {
            return Err(Error::InvalidBatch("expected a command row"));
        };
        if dense_len(&row, 4)? != 4 {
            return Err(Error::InvalidBatch(
                "a move needs an actor and three coordinates",
            ));
        }
        let id = unsigned(read(&row, 1)?)
            .filter(|&id| id > 0)
            .ok_or(Error::InvalidBatch("expected a nonzero actor handle"))?;
        if !can_move || grants.get(&id) != Some(&true) {
            return Err(Error::WriteDenied(id));
        }
        if !moved.insert(id) {
            return Err(Error::InvalidBatch("actor has multiple moves"));
        }
        let mut position = [0.0; 3];
        for (axis, coordinate) in position.iter_mut().enumerate() {
            let value = numeric(read(&row, axis + 2)?)
                .filter(|value| (-100.0..=100.0).contains(value))
                .ok_or(Error::InvalidBatch(
                    "coordinates must be finite and in -100..=100",
                ))?;
            *coordinate = value as f32;
        }
        commands.push(Command { id, position });
    }
    Ok(())
}

fn read(table: &Table, index: usize) -> Result<Value, Error> {
    table
        .raw_get(index)
        .map_err(|error| vm_error("read command batch", error))
}

fn dense_len(table: &Table, max: usize) -> Result<usize, Error> {
    let len = table.raw_len();
    if table.has_metatable() || len > max {
        return Err(Error::InvalidBatch("expected a plain, bounded array"));
    }
    let mut count = 0;
    for pair in table.pairs::<Value, Value>() {
        let (key, _) = pair.map_err(|error| vm_error("read array shape", error))?;
        if unsigned(key).is_none_or(|key| key == 0 || key as usize > len) {
            return Err(Error::InvalidBatch("expected dense array indices"));
        }
        count += 1;
    }
    if count != len {
        return Err(Error::InvalidBatch("array contains holes"));
    }
    Ok(len)
}

fn unsigned(value: Value) -> Option<u32> {
    let value = numeric(value)?;
    ((0.0..=f64::from(u32::MAX)).contains(&value) && value.fract() == 0.0).then_some(value as u32)
}

fn numeric(value: Value) -> Option<f64> {
    match value {
        Value::Integer(value) => Some(value as f64),
        Value::Number(value) => Some(value),
        _ => None,
    }
}
