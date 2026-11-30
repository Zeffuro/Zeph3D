# Script API reference

Use these bindings in attached Luau scripts and project Rust scripts compiled to WebAssembly. Movement uses the attached entity’s local translation. An invalid update faults the script instance and discards its pending changes.

## Luau

### ZephEntityUpdate

```luau
local update: ZephEntityUpdate = function(tick, actors, speed)
    return {}
end
return update
```

Return a callback from the script. It runs at 60 Hz and receives the tick, the actor snapshot, and the Luau Script component’s `speed` in units per second. Return `{}` to hold position. For a scene-wide script, return a callback that takes `tick` and `actors`.

### actors

```luau
local actor = actors[1]
local x = math.clamp(actor.x + speed / 60, -100, 100)
return {{actor.id, x, actor.y, actor.z}}
```

An attached script receives one read-only actor row with `id` equal to `1`. Return one array row in ID, X, Y, Z order to set its local translation. Each coordinate must be within −100 to 100.

### properties

```luau
--@property {"name":"offset","type":"vector3","default":[0,1.5,0]}

local update: ZephConfiguredUpdate<{ offset: { x: number, y: number, z: number } }> =
    function(tick, actors, speed, properties)
        local actor = actors[1]
        return {{actor.id, actor.x, properties.offset.y, actor.z}}
    end
return update
```

Declare Inspector properties in the opening comment header. The fourth callback argument holds the read-only per-entity values, including Inspector overrides. Types are `number`, `toggle`, `integer`, `integer_slider`, `number_slider`, `string`, `vector3`, `entity`, and `asset`. Sliders require `min` and `max`. Use bracket syntax for a property named with a Luau keyword, such as `properties["end"]`.

### Entity property

```luau
--@property {"name":"target","type":"entity","default":null}
return function(_tick, _actors, _speed, properties, gameplay)
    for _, event in ipairs(gameplay.triggers) do
        if event.trigger == properties.target and event.phase == "entered" then
            return {}, {values = {arrived = true}}
        end
    end
    return {}
end
```

Pick a scene entity in the Inspector. The value is its stable scene ID or `nil` when unset. This example uses a declared Toggle named `arrived` to supply the gameplay context and record entry into the selected trigger.

### Asset property

```luau
--@property {"name":"model","label":"Model asset","type":"asset","asset_kind":"mesh","default":null}
return function(_tick, _actors, _speed, properties)
    local selectedModel: string? = properties.model
    -- An assigned value is a stable ID such as "mesh/beacon".
    return {}
end
```

Use `mesh`, `texture`, `animation`, `environment`, `font`, or `audio` for `asset_kind`. The Inspector limits the picker and drops to that kind. Luau receives the asset ID as a string or `nil` when unset. Export follows the saved reference.

### ZephGameplayUpdate

```luau
return function(tick, actors, speed, properties, gameplay)
    if gameplay then
        return {}, nil
    end
    return {}
end
```

`ZephGameplayUpdate<T>` describes the callback when gameplay context is available. The fifth argument can carry gameplay variables, UI state and events, named actions, catalog data, and scripted camera state. `properties` can be `nil` when the script declares no properties.

Return movement first and optional `ZephGameplayWrites` second. A second result of `{visible = false}` hides the attached entity and its children while its script continues running.

### gameplay.camera

In a perspective character scene with **Allow Luau camera shots** enabled, `gameplay.camera` provides read-only `active`, `scripted`, and `can_request` flags. Return a camera command in the second result on the triggering update.

```luau
local camera = gameplay.camera
local interact = gameplay.actions[1].interact
if camera and camera.can_request and interact and interact.pressed then
    if not camera.active then
        return {}, { camera = {
            action = "play", view = "chest-wide", face = properties.look_at,
            hold_ticks = 72, return_ticks = 48,
        } }
    elseif camera.scripted then
        return {}, { camera = { action = "return" } }
    end
end
return {}
```

`play` requires an inactive shot and a saved perspective view ID. If the view has a path, playback starts at its first key when the shot starts and advances throughout the hold. `face` optionally names an entity the character should turn toward. `hold_ticks` accepts 1–600 and defaults to 120. `return_ticks` accepts 0–600 and defaults to 45. Zero cuts straight back to the follow camera. `return` starts the active scripted shot's configured return from the last displayed pose on the next fixed step.

The first accepted camera request in a fixed update applies at the next character step. An invalid request rejects the script's entire update. Respawn clears the shot and suppresses camera requests for that update. Hold and return durations count character steps. The follow camera keeps running on those steps so the eased return reaches its current pose.

### gameplay.values

```luau
local score = gameplay.values["game/score"]
if type(score) == "number" and score < 2147483647 then
    return {}, {values = {["game/score"] = score + 1}}
end
```

Read declared variables from this read-only map and write them in the second result’s `values` table. Use `game/` for project-wide names. Integer uses signed 32-bit values, Number uses finite double-precision values, Toggle uses booleans, and Text accepts up to 64 printable ASCII bytes. The example uses an Integer named `game/score`, which persists across scene changes in the same session.

### gameplay.integers

```luau
if gameplay.integers.score ~= nil then
    return {}, {integers = {score = 0}}
end
```

This read-only map contains the declared Integer variables. Write the Integer in either `integers` or `values` once per update.

### gameplay.triggers

```luau
for _, event in ipairs(gameplay.triggers) do
    if event.trigger == "pickup-volume" and event.phase == "entered" then
        return {}, {visible = false}
    end
end
```

Read the character’s trigger events for this update. Each event has a trigger entity ID and a phase of `entered`, `exited`, or `interacted`. Trigger connections apply their writes before scripts read `gameplay.values`. Declare a gameplay variable to supply the gameplay context in a trigger-only scene.

### Item lists

```luau
local items = gameplay.values["game/inventory"]
if type(items) == "table" and #items == 0 then
    return {}, {values = {["game/inventory"] = {{id = "relay-key", label = "Relay key"}}}}
end
```

An Item list is a read-only array under `gameplay.values`. Return a dense array to replace it or `{}` as the variable’s new value to clear it. Lists hold up to 4,096 records with unique lowercase IDs and labels of up to 64 printable ASCII bytes.

### gameplay.ui

```luau
local panel = gameplay.ui["inventory-panel"]
if panel then
    return {}, {ui = {["inventory-panel"] = {visible = true}}}
end
```

Index by the widget’s Inspector Script name. Each read-only row has `visible` and `enabled` flags. Return either flag or both in the second result’s `ui` table. Page, parent, and gameplay visibility also apply.

### gameplay.ui_events

```luau
for _, event in ipairs(gameplay.ui_events) do
    if event.kind == "activated" and event.name == "confirm-deploy" then
        return {}, {values = {deploy_confirmed = true}}
    end
end
```

Set a button action to Emit UI signal and choose its signal name. Each attached script receives the same ordered batch on the next fixed update. Each row carries `kind` and `name`. The example writes a declared Toggle named `deploy_confirmed`.

## Rust

### update

```rust
#[unsafe(no_mangle)]
pub extern "C" fn update(tick: u64) {
    let _ = tick;
}
```

Use the `update` function in the generated crate’s `src/lib.rs`. It runs at 60 Hz for each attachment. Add helpers through Insert… in the Scripts dock and call them during the update.

### input::action

```rust
let signal: input::ActionState = input::action(1, "signal_beacon");
```

In Scripts, choose **Insert… → Input actions**. During fixed update, pass a player slot from 1 to 4 and the action's stable name from **Project → Input Map**, such as `jump` or `signal_beacon`.

`ActionState` has three public Boolean fields. `held` is the current state. `pressed` and `released` report edges on this fixed tick. A short tap or wheel pulse can report both edges together. Reading the state leaves it available to other scripts. An unknown or inactive action returns three false fields. Gameplay action reads are inactive in menus that capture gameplay input.

Use `input::strength(player, name)` to read how far a held stick direction or trigger is pressed. It returns a value from 0 to 1. A held digital binding returns 1. A released action or a same-tick digital pulse has strength 0. Check `pressed` to handle pulses.

In the standalone player, Space can trigger the default `jump` action in a scene whose Rust script reads input. Shift+Space controls playback.

### catalog::item

```rust
pub fn item<'a>(id: &str, buffer: &'a mut [u8]) -> Option<Item<'a>>
```

In **Scripts → Insert… → Gameplay catalog**, add the read-only helpers. Pass a stable catalog ID from **Project Settings → Gameplay Catalog** during fixed update. Use `[0; catalog::BUFFER_BYTES]` to hold any record. An item exposes UTF-8 `name` and `description` fields.

```rust
let mut buffer = [0; catalog::BUFFER_BYTES];
if let Some(item) = catalog::item("ceramic-fuse", &mut buffer) {
    let name = item.name;
    // Use the borrowed name before reusing the buffer.
}
```

Catalog lookups return `None` for a missing record, an invalid ID, or a buffer too small to hold the record. Returned text borrows the buffer.

### catalog::quest

```rust
pub fn quest<'a>(id: &str, buffer: &'a mut [u8]) -> Option<Quest<'a>>
```

A quest exposes `title`, `objective`, and the optional `required_item` and `dialogue` IDs. Use the linked IDs for subsequent lookups. Keep player progress in gameplay variables.

### catalog::quest_stage

```rust
pub fn quest_stage<'a>(id: &str, index: u32, buffer: &'a mut [u8]) -> Option<QuestStage<'a>>
```

Read an authored stage using its zero-based index. A stage exposes its `id`, `objective`, completion `signal`, and optional `required_item` ID. Use the current stage's stable ID in saved player state so reordering the Catalog keeps the stage identifiable.

### catalog::dialogue

```rust
pub fn dialogue<'a>(id: &str, buffer: &'a mut [u8]) -> Option<Dialogue<'a>>
```

A dialogue record exposes `speaker`, `text`, and the optional `next` dialogue ID.

### catalog::dialogue_choice

```rust
pub fn dialogue_choice<'a>(
    id: &str, index: u32, buffer: &'a mut [u8],
) -> Option<DialogueChoice<'a>>
```

Read a choice in authored order using its zero-based index. The returned fields are the choice `id`, its `label`, and the destination dialogue ID in `next`. An index past the last choice returns `None`.

### position

```rust
let x = unsafe { position(1, 0) };
```

The generated starter reads position with actor handle `1` for the attached entity. Choose axis `0` for X, `1` for Y, or `2` for Z. Insert Read position to use `self_position()` for all three coordinates.

### move_actor

```rust
unsafe { move_actor(1, 0.0, 1.5, 0.0) };
```

The generated starter sets a position with actor handle `1` followed by X, Y, and Z. Insert Move entity to call `set_self_position` with just the coordinates.

### self_position

```rust
let [x, y, z] = self_position();
```

Insert Read position to get the attached entity’s current local translation as `[f32; 3]`.

### set_self_position

```rust
let [x, y, z] = self_position();
set_self_position((x + 0.02).clamp(-100.0, 100.0), y, z);
```

Insert Move entity to set local translation. Submit one move per update with each coordinate within −100 to 100.

### read_wave_count

```rust
//@property {"name":"wave_count","type":"integer_slider","default":3,"min":1,"max":12}
```

Declare Inspector properties in the comment header of `src/lib.rs` before the first item or `#![...]` attribute. Insert Read property to generate a helper named `read_` plus the property name. This example generates `read_wave_count() -> i32`.

Number and Number Slider return `f32`, Toggle returns `bool`, Integer and Integer Slider return `i32`, and Vector3 returns `[f32; 3]`. A String helper takes `&mut [u8; 1024]` and returns `Option<&str>`.

### read_target

```rust
//@property {"name":"target","type":"entity","default":null}
```

Place the declaration in the Rust script header. Insert **Read property** to generate `read_target(&mut [u8; 64]) -> Option<&str>`. After Build, choose the target on the attached entity in the Inspector. Call the helper during fixed update to read its stable scene ID. An unset property returns `None`.

### read_model

```rust
//@property {"name":"model","label":"Model asset","type":"asset","asset_kind":"mesh","default":null}
```

Insert **Read property** to generate `read_model(&mut [u8; 255]) -> Option<&str>`. Build, select or drop a mesh in the Inspector, and call the helper during fixed update. The return value borrows the namespaced ID from your buffer. An unset property returns `None`.

### gameplay::integer

```rust
let score: Option<i32> = gameplay::integer("game/score");
```

Insert Gameplay variables for this and the other `gameplay` helpers. Reads return `None` for missing variables or the wrong type. Use `game/` for project-wide names.

### gameplay::set_integer

```rust
gameplay::set_integer("game/score", 0);
```

Write a signed 32-bit Integer. A script can read its own writes during the update. Other scripts see them after the update succeeds.

### gameplay::number

```rust
let charge: Option<f64> = gameplay::number("charge");
```

Read a declared Number.

### gameplay::set_number

```rust
gameplay::set_number("charge", 0.75);
```

Write a finite `f64` to a declared Number.

### gameplay::toggle

```rust
let open: Option<bool> = gameplay::toggle("inventory_open");
```

Read a declared Toggle.

### gameplay::set_toggle

```rust
gameplay::set_toggle("inventory_open", true);
```

Write a `bool` to a declared Toggle.

### gameplay::text

```rust
let mut buffer = [0; 64];
let tip: Option<&str> = gameplay::text("course_tip", &mut buffer);
```

Read Text into a caller-provided buffer. A 64-byte buffer fits any Text value. A buffer that is too small produces `None`.

### gameplay::set_text

```rust
gameplay::set_text("course_tip", "Course complete");
```

Write up to 64 printable ASCII bytes to a declared Text.

### gameplay::items_json_len

```rust
let bytes: Option<usize> = gameplay::items_json_len("game/inventory");
```

Get the byte length of a declared Item list’s JSON before reading it.

### gameplay::items_json

```rust
let mut buffer = [0; 256];
let items: Option<&str> = gameplay::items_json("game/inventory", &mut buffer);
```

Read an Item list into a buffer sized with `gameplay::items_json_len`. The fixed buffer in this example works for small lists. The read returns `None` if the buffer is too small.

### gameplay::set_items_json

```rust
gameplay::set_items_json("game/inventory", r#"{"items":[{"id":"relay-key","label":"Relay key"}]}"#);
```

Replace a declared Item list using up to 1 MiB of JSON. Use distinct lowercase item IDs. Pass `{"items":[]}` to clear the list.

### ui_widgets::visible

```rust
let visible: Option<bool> = ui_widgets::visible("inventory-panel");
```

Insert UI widget access for this and the other `ui_widgets` helpers. Read the widget’s own visibility by its Inspector Script name. An unknown name returns `None`.

### ui_widgets::set_visible

```rust
if ui_widgets::visible("inventory-panel").is_some() {
    ui_widgets::set_visible("inventory-panel", true);
}
```

Set the named widget’s own visibility flag. Page, parent, and gameplay visibility also apply.

### ui_widgets::enabled

```rust
let enabled: Option<bool> = ui_widgets::enabled("equip-button");
```

Read the named widget’s own enabled flag. An unknown name returns `None`.

### ui_widgets::set_enabled

```rust
if ui_widgets::enabled("equip-button").is_some() {
    ui_widgets::set_enabled("equip-button", false);
}
```

Set the named widget’s own enabled flag. Use a read first when the same script runs in scenes with different widgets.

### ui_widgets::activation_count

```rust
let count: usize = ui_widgets::activation_count();
```

Count the UI signals available in this update. The latest 32 pending activations are retained while paused. Scene travel and restart clear pending signals.

### ui_widgets::activation_name

```rust
let mut buffer = [0; 64];
for index in 0..ui_widgets::activation_count() {
    if ui_widgets::activation_name(index, &mut buffer) == Some("confirm-deploy") {
        gameplay::set_toggle("deploy_confirmed", true);
    }
}
```

Read a signal name by its zero-based index using a caller-provided buffer. A 64-byte buffer fits any signal name. The example also uses the Gameplay variables helpers to write a declared Toggle.
