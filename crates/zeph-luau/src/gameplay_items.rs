use mlua::{Table, Value};
use zeph_gameplay::{GameplayItem, GameplayItems, MAX_GAMEPLAY_ITEMS, MAX_GAMEPLAY_TEXT_BYTES};

use crate::{Error, vm_error};

pub(super) fn decode(value: Value) -> Result<GameplayItems, Error> {
    let list = super::gameplay::plain_table(value)?;
    let length = list.raw_len();
    if length > MAX_GAMEPLAY_ITEMS {
        return Err(Error::InvalidBatch("item list is limited to 4096 entries"));
    }
    let mut items = vec![None; length];
    for entry in list.pairs::<Value, Value>() {
        let (index, row) = entry.map_err(|error| vm_error("read item list", error))?;
        let index = match index {
            Value::Integer(index) => usize::try_from(index).ok(),
            Value::Number(index)
                if index.fract() == 0.0 && (1.0..=length as f64).contains(&index) =>
            {
                Some(index as usize)
            }
            _ => None,
        };
        let slot = index
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| items.get_mut(index))
            .ok_or(Error::InvalidBatch("item list must be a dense array"))?;
        *slot = Some(decode_item(super::gameplay::plain_table(row)?)?);
    }
    let items = items
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or(Error::InvalidBatch("item list must be a dense array"))?;
    GameplayItems::try_from(items).map_err(Error::InvalidBatch)
}

fn decode_item(row: Table) -> Result<GameplayItem, Error> {
    let mut id = None;
    let mut label = None;
    let mut icon = None;
    for pair in row.pairs::<Value, Value>() {
        let (Value::String(key), Value::String(value)) =
            pair.map_err(|error| vm_error("read gameplay item", error))?
        else {
            return Err(Error::InvalidBatch("gameplay item fields must be strings"));
        };
        let (field, limit) = match key.as_bytes().as_ref() {
            b"id" => (&mut id, MAX_GAMEPLAY_TEXT_BYTES),
            b"label" => (&mut label, MAX_GAMEPLAY_TEXT_BYTES),
            b"icon" => (&mut icon, 255),
            _ => return Err(Error::InvalidBatch("unknown gameplay item field")),
        };
        if value.as_bytes().len() > limit {
            return Err(Error::InvalidBatch(
                "gameplay item field exceeds its byte limit",
            ));
        }
        *field = Some(
            value
                .to_str()
                .map_err(|error| vm_error("read item text", error))?
                .to_string(),
        );
    }
    id.zip(label)
        .map(|(id, label)| GameplayItem { id, label, icon })
        .ok_or(Error::InvalidBatch(
            "gameplay item requires string id and label",
        ))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use zeph_gameplay::GameplayValue;

    use crate::{Capabilities, GameplayInput, Script};

    use super::*;

    #[test]
    fn gameplay_items_roundtrip_cache_and_reject_invalid_writes() -> Result<(), Error> {
        let initial = GameplayItems::try_from(vec![GameplayItem {
            id: "beacon".into(),
            label: "Beacon".into(),
            icon: Some("texture/inventory/beacon".into()),
        }])
        .unwrap();
        let values = BTreeMap::from([("game/inventory".to_owned(), GameplayValue::Items(initial))]);
        let run = |script: &mut Script, tick| {
            script
                .step_with_gameplay(
                    tick,
                    &[],
                    1.0,
                    GameplayInput {
                        triggers: &[],
                        values: &values,
                        ui: &BTreeMap::new(),
                        ui_events: &[],
                        actions: None,
                    },
                )
                .map(|(_, writes)| writes)
        };
        let mut script = Script::new(
            "list",
            r#"
            local previous
            return function(_, _, _, _, gameplay)
                assert(next(gameplay.ui) == nil)
                local list = gameplay.values['game/inventory']
                assert(list[1].id == 'beacon' and list[1].label == 'Beacon')
                assert(list[1].icon == 'texture/inventory/beacon')
                assert(previous == nil or previous == list)
                previous = list
                return {}, {values = {['game/inventory'] = {
                    list[1],
                    {id = 'key', label = 'Key'},
                    {id = 'map', label = 'Map', icon = 'texture/inventory/maps/blueprint-for-the-old-drawbridge-in-the-lower-store-room'}
                }}}
            end
        "#,
            Capabilities::default(),
        )?;
        for tick in 0..3 {
            let writes = run(&mut script, tick)?;
            let GameplayValue::Items(written) = &writes.values["game/inventory"] else {
                unreachable!()
            };
            let [beacon, key, map] = written.as_slice() else {
                unreachable!()
            };
            assert_eq!(beacon.icon.as_deref(), Some("texture/inventory/beacon"));
            assert_eq!(key.id, "key");
            assert_eq!(key.icon, None);
            assert_eq!(
                map.icon.as_deref(),
                Some(
                    "texture/inventory/maps/blueprint-for-the-old-drawbridge-in-the-lower-store-room"
                )
            );
        }
        for update in [
            "return {}, {values = {['game/inventory'] = {{id = 'same', label = ''}, {id = 'same', label = ''}}}}",
            "return {}, {values = {['game/inventory'] = {[2] = {id = 'beacon', label = ''}}}}",
            "g.values['game/inventory'][1].id = 'another'; return {}",
            "g.values['game/inventory'][1].icon = 'texture/another'; return {}",
            "return {}, {values = {['game/inventory'] = {{id = 'map', label = 'Map', icon = 'mesh/map'}}}}",
            "return {}, {values = {['game/inventory'] = {{id = 'map', label = 'Map', icon = 1}}}}",
        ] {
            let mut script = Script::new(
                "invalid",
                &format!("return function(_, _, _, _, g) {update} end"),
                Capabilities::default(),
            )?;
            assert!(run(&mut script, 0).is_err());
        }
        Ok(())
    }
}
