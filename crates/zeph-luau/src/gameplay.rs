use std::collections::BTreeMap;

use mlua::{Lua, Table, Value};
use zeph_gameplay::{
    GameplayCatalog, GameplayItems, GameplayNumber, GameplayValue, UiActivation, UiWidgetPatch,
    UiWidgetPatches, UiWidgetStates,
    runtime_entities::{WorldSelection, host, visual_pointer_events},
    valid_gameplay_text,
};
use zeph_input::InputFrame;

use crate::{
    CameraCommand, CameraInput, Error, gameplay_camera, runtime_entities::Entity, vm_error,
};

pub struct TriggerEvent {
    pub trigger: Box<str>,
    pub phase: &'static str,
}

pub struct GameplayInput<'a> {
    pub triggers: &'a [TriggerEvent],
    pub values: &'a BTreeMap<String, GameplayValue>,
    pub ui: &'a UiWidgetStates,
    pub ui_events: &'a [UiActivation],
    pub actions: Option<&'a InputFrame>,
}

#[derive(Default)]
pub struct GameplayExtensions<'a> {
    pub entity: Option<zeph_gameplay::properties::EntityProperties>,
    pub catalog: Option<&'a GameplayCatalog>,
    pub camera: Option<CameraInput<'a>>,
    pub outline: Option<zeph_gameplay::OutlineStyle>,
}

#[derive(Default)]
pub struct GameplayWrites {
    pub entity: Option<zeph_gameplay::properties::EntityProperties>,
    pub values: BTreeMap<String, GameplayValue>,
    pub visible: Option<bool>,
    pub ui: UiWidgetPatches,
    pub camera: Option<CameraCommand>,
    pub outline: Option<zeph_gameplay::OutlineStyle>,
}

#[derive(Default)]
pub(super) struct Snapshots {
    items: BTreeMap<String, (GameplayItems, Table)>,
    empty: Option<(Option<WorldSelection>, Table)>,
    empty_visual_pointer_events: Option<Table>,
    world_selection: Option<(WorldSelection, Table)>,
}

impl Snapshots {
    fn retain(&mut self, values: &BTreeMap<String, GameplayValue>) {
        self.items.retain(|name, (prior, _)| matches!(values.get(name), Some(GameplayValue::Items(current)) if prior == current));
    }

    fn item_table(&mut self, lua: &Lua, name: &str, items: &GameplayItems) -> mlua::Result<Table> {
        if let Some((_, table)) = self.items.get(name) {
            return Ok(table.clone());
        }
        let table = lua.create_table_with_capacity(items.as_slice().len(), 0)?;
        for (index, item) in items.as_slice().iter().enumerate() {
            let row = lua.create_table_with_capacity(0, 2 + usize::from(item.icon.is_some()))?;
            row.raw_set("id", item.id.as_str())?;
            row.raw_set("label", item.label.as_str())?;
            if let Some(icon) = &item.icon {
                row.raw_set("icon", icon.as_str())?;
            }
            row.set_readonly(true);
            table.raw_set(index + 1, row)?;
        }
        table.set_readonly(true);
        self.items
            .insert(name.to_owned(), (items.clone(), table.clone()));
        Ok(table)
    }

    fn visual_pointer_events(
        &mut self,
        lua: &Lua,
        first: Option<visual_pointer_events::Event>,
    ) -> mlua::Result<Table> {
        let Some(first) = first else {
            if let Some(empty) = &self.empty_visual_pointer_events {
                return Ok(empty.clone());
            }
            let empty = lua.create_table()?;
            empty.set_readonly(true);
            self.empty_visual_pointer_events = Some(empty.clone());
            return Ok(empty);
        };
        let rows = lua.create_table_with_capacity(2, 0)?;
        let events = std::iter::once(first).chain((1..).map_while(host::visual_pointer_event));
        for (index, event) in events.enumerate() {
            let row = lua.create_table_with_capacity(0, 2)?;
            row.raw_set("phase", event.phase.as_str())?;
            if let Some(entity) = event.entity {
                row.raw_set("entity", Entity(entity))?;
            }
            row.set_readonly(true);
            rows.raw_set(index + 1, row)?;
        }
        rows.set_readonly(true);
        Ok(rows)
    }

    fn world_selection(&mut self, lua: &Lua, selection: WorldSelection) -> mlua::Result<Table> {
        if let Some((previous, table)) = &self.world_selection
            && *previous == selection
        {
            return Ok(table.clone());
        }
        let table = lua.create_table_with_capacity(
            0,
            usize::from(selection.focused.is_some()) + usize::from(selection.activated.is_some()),
        )?;
        if let Some(entity) = selection.focused {
            table.raw_set("focused", Entity(entity))?;
        }
        if let Some(entity) = selection.activated {
            table.raw_set("activated", Entity(entity))?;
        }
        table.set_readonly(true);
        self.world_selection = Some((selection, table.clone()));
        Ok(table)
    }
}

pub(super) fn snapshot(
    lua: &Lua,
    input: &GameplayInput<'_>,
    snapshots: &mut Snapshots,
    catalog: Option<Table>,
    extensions: &GameplayExtensions<'_>,
) -> mlua::Result<Table> {
    snapshots.retain(input.values);
    let native_count = host::trigger_event_count();
    let first_pointer_event = host::visual_pointer_event(0);
    let world_selection = host::world_selection();
    let cache_empty = native_count == 0
        && first_pointer_event.is_none()
        && input.triggers.is_empty()
        && input.values.is_empty()
        && input.ui.is_empty()
        && input.ui_events.is_empty()
        && input.actions.is_none()
        && catalog.is_none()
        && extensions.entity.is_none()
        && extensions.camera.is_none()
        && extensions.outline.is_none()
        && (world_selection.is_some()
            || host::has_trigger_source()
            || host::has_visual_pointer_source());
    if cache_empty
        && let Some((cached_selection, empty)) = &snapshots.empty
        && *cached_selection == world_selection
    {
        return Ok(empty.clone());
    }
    let triggers = snapshot_triggers(lua, input.triggers, native_count)?;

    let integers = input
        .values
        .values()
        .any(|value| value.integer().is_none())
        .then(|| lua.create_table_with_capacity(0, input.values.len()))
        .transpose()?;
    let values = lua.create_table_with_capacity(0, input.values.len())?;
    for (name, value) in input.values {
        let value = match value {
            GameplayValue::Integer(value) => {
                if let Some(integers) = &integers {
                    integers.raw_set(name.as_str(), *value)?;
                }
                Value::Integer((*value).into())
            }
            GameplayValue::Number(value) => Value::Number(value.get()),
            GameplayValue::Toggle(value) => Value::Boolean(*value),
            GameplayValue::Text(value) => Value::String(lua.create_string(value)?),
            GameplayValue::Items(value) => Value::Table(snapshots.item_table(lua, name, value)?),
        };
        values.raw_set(name.as_str(), value)?;
    }
    values.set_readonly(true);
    let integers = integers.unwrap_or_else(|| values.clone());
    integers.set_readonly(true);

    let ui = lua.create_table_with_capacity(0, input.ui.len())?;
    for (name, state) in input.ui {
        let widget = lua.create_table_with_capacity(0, 2)?;
        widget.raw_set("visible", state.visible)?;
        widget.raw_set("enabled", state.enabled)?;
        widget.set_readonly(true);
        ui.raw_set(name.as_str(), widget)?;
    }
    ui.set_readonly(true);

    let ui_events = lua.create_table_with_capacity(input.ui_events.len(), 0)?;
    for (index, event) in input.ui_events.iter().enumerate() {
        let row = lua.create_table_with_capacity(0, 2)?;
        row.raw_set("name", event.name.as_ref())?;
        row.raw_set("kind", "activated")?;
        row.set_readonly(true);
        ui_events.raw_set(index + 1, row)?;
    }
    ui_events.set_readonly(true);

    let fields = 7
        + usize::from(world_selection.is_some())
        + usize::from(catalog.is_some())
        + usize::from(extensions.camera.is_some())
        + usize::from(extensions.outline.is_some());
    let context = lua.create_table_with_capacity(0, fields)?;
    context.raw_set("triggers", triggers)?;
    context.raw_set("integers", integers)?;
    context.raw_set("values", values)?;
    context.raw_set("ui", ui)?;
    context.raw_set("ui_events", ui_events)?;
    context.raw_set(
        "visual_pointer_events",
        snapshots.visual_pointer_events(lua, first_pointer_event)?,
    )?;
    context.raw_set("actions", snapshot_actions(lua, input.actions)?)?;
    if let Some(selection) = world_selection {
        context.raw_set(
            "world_selection",
            snapshots.world_selection(lua, selection)?,
        )?;
    }
    if let Some(catalog) = catalog {
        context.raw_set("catalog", catalog)?;
    }
    if let Some(style) = extensions.outline {
        context.raw_set("outline", crate::gameplay_outline::snapshot(lua, style)?)?;
    }
    if let Some(camera) = &extensions.camera {
        context.raw_set("camera", gameplay_camera::snapshot(lua, camera)?)?;
    }
    context.set_readonly(true);
    if cache_empty {
        snapshots.empty = Some((world_selection, context.clone()));
    }
    Ok(context)
}

fn snapshot_triggers(
    lua: &Lua,
    legacy: &[TriggerEvent],
    native_count: usize,
) -> mlua::Result<Table> {
    let triggers = lua.create_table_with_capacity(native_count + legacy.len(), 0)?;
    for index in 0..native_count {
        let event = host::trigger_event(index)
            .ok_or_else(|| mlua::Error::runtime("missing native trigger event"))?;
        let fields =
            2 + usize::from(event.trigger_entity.is_some()) + usize::from(event.actor.is_some());
        let row = lua.create_table_with_capacity(0, fields)?;
        host::with_trigger_id(index, |trigger| {
            let trigger =
                trigger.ok_or_else(|| mlua::Error::runtime("missing native trigger ID"))?;
            row.raw_set("trigger", trigger)
        })?;
        row.raw_set("phase", event.phase.as_str())?;
        if let Some(entity) = event.trigger_entity {
            row.raw_set("trigger_entity", Entity(entity))?;
        }
        if let Some(actor) = event.actor {
            row.raw_set("actor", Entity(actor))?;
        }
        row.set_readonly(true);
        triggers.raw_set(index + 1, row)?;
    }
    for (index, event) in legacy.iter().enumerate() {
        let row = lua.create_table_with_capacity(0, 2)?;
        row.raw_set("trigger", event.trigger.as_ref())?;
        row.raw_set("phase", event.phase)?;
        row.set_readonly(true);
        triggers.raw_set(native_count + index + 1, row)?;
    }
    triggers.set_readonly(true);
    Ok(triggers)
}

fn snapshot_actions(lua: &Lua, frame: Option<&InputFrame>) -> mlua::Result<Table> {
    let actions = lua.create_table_with_capacity(4, 0)?;
    for index in 0..4 {
        let player = lua.create_table()?;
        if let Some(frame) = frame {
            let input = &frame.players[index];
            for (action, state) in input.active_actions() {
                let row = lua.create_table_with_capacity(0, 4)?;
                row.raw_set("held", state.held)?;
                row.raw_set("pressed", state.pressed)?;
                row.raw_set("released", state.released)?;
                row.raw_set("strength", input.strength(action))?;
                row.set_readonly(true);
                player.raw_set(action.name(), row)?;
            }
        }
        player.set_readonly(true);
        actions.raw_set(index + 1, player)?;
    }
    actions.set_readonly(true);
    Ok(actions)
}

pub(super) fn decode(
    output: Value,
    input: &GameplayInput<'_>,
    extensions: &GameplayExtensions<'_>,
) -> Result<GameplayWrites, Error> {
    let mut writes = GameplayWrites::default();
    if output.is_nil() {
        return Ok(writes);
    }
    for pair in plain_table(output)?.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|error| vm_error("read gameplay writes", error))?;
        let Value::String(key) = key else {
            return Err(Error::InvalidBatch("expected a named gameplay write"));
        };
        match key.as_bytes().as_ref() {
            b"visible" => {
                let Value::Boolean(visible) = value else {
                    return Err(Error::InvalidBatch("visible must be a boolean"));
                };
                writes.visible = Some(visible);
            }
            field @ (b"integers" | b"values") => {
                for entry in plain_table(value)?.pairs::<Value, Value>() {
                    let (name, value) =
                        entry.map_err(|error| vm_error("read gameplay values", error))?;
                    let Value::String(name) = name else {
                        return Err(Error::InvalidBatch("expected a gameplay variable name"));
                    };
                    let name = name
                        .to_str()
                        .map_err(|error| vm_error("read gameplay variable name", error))?;
                    let name: &str = name.as_ref();
                    let initial = input.values.get(name).ok_or(Error::InvalidBatch(
                        "gameplay variable has not been declared",
                    ))?;
                    if field == b"integers" && initial.integer().is_none() {
                        return Err(Error::InvalidBatch(
                            "integers only accepts integer variables",
                        ));
                    }
                    let value = decode_value(initial, value)?;
                    if writes.values.insert(name.to_owned(), value).is_some() {
                        return Err(Error::InvalidBatch("gameplay variable written twice"));
                    }
                }
            }
            b"ui" => writes.ui = decode_ui(value, input.ui)?,
            b"camera" => {
                writes.camera = Some(gameplay_camera::decode(value, extensions.camera.as_ref())?)
            }
            b"outline" => {
                writes.outline = Some(crate::gameplay_outline::decode(value, extensions.outline)?)
            }
            _ => return Err(Error::InvalidBatch("unknown gameplay write")),
        }
    }
    Ok(writes)
}

fn decode_ui(value: Value, widgets: &UiWidgetStates) -> Result<UiWidgetPatches, Error> {
    let mut patches = UiWidgetPatches::new();
    for pair in plain_table(value)?.pairs::<Value, Value>() {
        let (name, value) = pair.map_err(|error| vm_error("read UI widget writes", error))?;
        let Value::String(name) = name else {
            return Err(Error::InvalidBatch("expected a UI widget name"));
        };
        let name = name
            .to_str()
            .map_err(|error| vm_error("read UI widget name", error))?;
        let name: &str = name.as_ref();
        if !widgets.contains_key(name) {
            return Err(Error::InvalidBatch("unknown UI widget"));
        }

        let mut patch = UiWidgetPatch::default();
        for pair in plain_table(value)?.pairs::<Value, Value>() {
            let (Value::String(key), Value::Boolean(value)) =
                pair.map_err(|error| vm_error("read UI widget patch", error))?
            else {
                return Err(Error::InvalidBatch(
                    "expected a named boolean UI widget field",
                ));
            };
            match key.as_bytes().as_ref() {
                b"visible" => patch.visible = Some(value),
                b"enabled" => patch.enabled = Some(value),
                _ => return Err(Error::InvalidBatch("unknown UI widget field")),
            }
        }
        if patch.visible.is_none() && patch.enabled.is_none() {
            return Err(Error::InvalidBatch("empty UI widget patch"));
        }
        patches.insert(name.to_owned(), patch);
    }
    Ok(patches)
}

fn decode_value(initial: &GameplayValue, value: Value) -> Result<GameplayValue, Error> {
    match (initial, value) {
        (GameplayValue::Integer(_), Value::Integer(value)) => i32::try_from(value)
            .map(GameplayValue::Integer)
            .map_err(|_| {
                Error::InvalidBatch("gameplay integer is outside the signed 32-bit range")
            }),
        (GameplayValue::Integer(_), Value::Number(value))
            if value.fract() == 0.0
                && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value) =>
        {
            Ok(GameplayValue::Integer(value as i32))
        }
        (GameplayValue::Toggle(_), Value::Boolean(value)) => Ok(GameplayValue::Toggle(value)),
        (GameplayValue::Number(_), Value::Number(value)) => decode_number(value),
        (GameplayValue::Number(_), Value::Integer(value)) => decode_number(value as f64),
        (GameplayValue::Text(_), Value::String(value)) => {
            if !valid_gameplay_text(value.as_bytes().as_ref()) {
                return Err(Error::InvalidBatch(
                    "gameplay text must have at most 64 printable ASCII bytes",
                ));
            }
            let value = value
                .to_str()
                .map_err(|error| vm_error("read gameplay text", error))?;
            Ok(GameplayValue::Text(value.to_string()))
        }
        (GameplayValue::Items(_), value) => {
            super::gameplay_items::decode(value).map(GameplayValue::Items)
        }
        _ => Err(Error::InvalidBatch(
            "gameplay value does not match the declared type",
        )),
    }
}

fn decode_number(value: f64) -> Result<GameplayValue, Error> {
    GameplayNumber::try_from(value)
        .map(GameplayValue::Number)
        .map_err(Error::InvalidBatch)
}

pub(super) fn plain_table(value: Value) -> Result<Table, Error> {
    match value {
        Value::Table(table) if !table.has_metatable() => Ok(table),
        _ => Err(Error::InvalidBatch(
            "expected a plain gameplay writes table",
        )),
    }
}

#[cfg(test)]
mod trigger_tests;
#[cfg(test)]
mod visual_pointer_tests;
