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

### entities

Give the script an Inspector property of type Entity and assign a scene object to it. In this example the script lives on a switch. Its `door` field points to a different entity in the Hierarchy.

```luau
--@property {"name":"door","type":"entity","default":null}
local door = entities.door

return function(tick)
    if tick == 1 and door then
        door.transform.translation = {x = 0, y = 2, z = 0}
        if door.outline then door.outline.enabled = true end
    end
    return {}
end
```

An unassigned field gives `nil`. Read and write components during fixed update. Transform supports local translation, XYZ rotation in degrees and scale. Outline supports enabled, width, red, green, blue, pixelated and on_hover on supported visuals. Physics and movement drivers own the transforms they control, including fixed parents. A rejected Luau write faults that attachment and rolls back its changes for the tick. The saved assignment follows prefab instances. Use `script.door` when you need the assigned scene ID for an event comparison.

For a game component, assign the entity that owns it. A switch with an Entity property named `guard` can pause its patrol during an update.

```luau
local guard = entities.guard
return function()
    local patrol = if guard then guard:component("showcase/patrol") else nil
    if patrol then patrol.enabled = false end
    return {}
end
```

The component lookup returns `nil` if the target lacks the component. Scripts offers field completion for registered component IDs. The Patrol example exposes `enabled`, `speed`, and `range` for editing. Its read-only `distance` reports the current displacement from its start. Luau Tools marks writes to typed read-only fields in strict scripts. Inspect the target entity through CLI, MCP or editor control to see the registered access and descriptions under `referenced_fields`.

### Another entity's animation

Declare an Entity field such as `target` and assign the visual with the Animation State Machine in the script's Inspector. In a transition, choose an animation input condition and pick a toggle or number declared by the graph. Use that input's name in the script.

In **Scripts → Insert**, choose **Entity fixed update** to start a blank script. **Read animation state** adds a helper to a script with a callback.

```lua
return function(tick)
    local target = entities.target
    local animator = if target then target:component("zeph/animation-state-machine") else nil
    if animator and animator.state == "Idle" and tick == 30 then
        animator.armed = true
    end
    return {}
end
```

`state` gives the active state name at the start of the fixed update. It is read-only. Successful input writes are visible to the same script immediately and reach the graph before animation advances that tick. The graph takes transitions in its authored order. Each visual starts with the graph's defaults and keeps its own values, including visuals in separate copies of the same prefab.

### physics.raycast3d

Attach a script to a Hierarchy entity and give the target a 3D collider. To highlight a hit target, add **Outline** to the same entity as its collider. Start with **Enabled** and **On hover** off if the ray should control whether the outline is visible.

```luau
local selected
return function()
    local hit, issue = physics.raycast3d({x=0, y=1, z=0}, {x=0, y=0, z=-1}, 8)
    if issue then return {} end
    local target = if hit then hit.entity else nil
    if target ~= selected then
        if selected then selected:set_outline_enabled(false) end
        if target then target:set_outline_enabled(true) end
        selected = target
    end
    return {}
end
```

The nearest hit has world-space `position`, surface `normal`, `distance` and an optional `entity`. Terrain can return a hit without an entity. Pass optional `mask`, `include_sensors` or `exclude_self` fields to select collision layers, include triggers or hit the caller's own collider. Defaults include all layers, skip sensors and exclude self. A miss returns `nil`. An unavailable 3D world or invalid ray returns an error string as the second value.

`hit.entity:translation()` reads the current local Transform translation. A missing or retired target returns `nil`. `set_outline_enabled` returns whether the write was accepted for the current tick. The write requires an existing Outline on a supported visual and commits only after a successful update. A script can retain the handle for the current Play instance. Restart and scene changes invalidate runtime handles.

### Visual pointer events

In **Scene Settings → Script input**, enable **Visual pointer events**. The next fixed update receives an `exited` event for the previous target followed by an `entered` event for the new target. Holding the pointer over the same object produces no new events. The pointer can change targets when geometry or the camera moves. When UI captures the pointer or the pointer leaves the view, the world target clears. A [Pointer Area](gameplay.md#react-to-a-pointer) lets the same events target a local rectangle, a box, or an entity with no visual.

In Luau, read `gameplay.visual_pointer_events` from your update function. Each frozen row contains `phase` and `entity`. An exit from a retired visual still arrives with `entity` set to `nil`.

```luau
return function(_, _, _, _, gameplay)
    for _, event in ipairs(gameplay.visual_pointer_events) do
        if event.entity then
            event.entity:set_outline_enabled(event.phase == "entered")
        end
    end
    return {}
end
```

In a project Rust script, use **Insert → Visual pointer events**, then read the same transitions in `update`.

```rust
use runtime_entities::visual_pointer_events::{self, Phase};

for event in visual_pointer_events::iter() {
    if let Some(entity) = event.entity {
        entity.set_outline_enabled(event.phase == Phase::Entered);
    }
}
```

For this example, add **Outline** to the visuals you want to highlight and start with **Enabled** and **Only on pointer hover** both cleared. The event also works for visuals with no Outline. The handle supports the same operations as a ray hit or trigger participant.

### World selection

After you [configure World Selection](gameplay.md#select-world-objects-with-a-keyboard-or-controller), both script languages can read the current focused entity and the entity activated on this fixed tick. Holding an activation button produces one activation per press. The fields are optional when there is no eligible entity. The snapshot is independent of cursor hover.

In Luau, read `gameplay.world_selection` in the update function.

```luau
return function(_, _, _, _, gameplay)
    local selection = gameplay.world_selection
    local activated = selection and selection.activated
    if activated then
        activated:set_outline_enabled(true)
    end
    return {}
end
```

In a project Rust script, use **Insert → World selection**. The helper supplies `world_selection::focused()` and `world_selection::activated()`.

```rust
use runtime_entities::world_selection;

if let Some(entity) = world_selection::activated() {
    entity.set_outline_enabled(true);
}
```

Both examples use the activated entity's existing Outline. Your script can also bind it to a gameplay variable, play an animation, or use another operation available on a live entity handle.

### Properties on a live entity handle

Ray hits, trigger participants and spawned roots carry the same `RuntimeEntity` handle. In a fixed update, use `target.transform` for its local Transform, `target.outline` for its existing Outline, or `target:component("zeph/animation-state-machine")` to read `state` and edit named inputs. A missing component or retired target returns `nil`.

```lua
local target = hit.entity
local animator = target and target:component("zeph/animation-state-machine")
if animator and animator.state == "Idle" then
    animator.armed = true
end
```

Use `root:child(1)` to reach the first direct child in Hierarchy order after a spawned root becomes live. Spawn returns a group root. Visuals, animation graphs and game components stay on their authored members. A visual child can have a writable Transform even when a collider, controller or other movement driver owns the parent.

Add Outline to the visual in the prefab to give each spawned copy its own style. Script writes affect only the targeted copy, and **Only on pointer hover** follows that copy's pointer target.

```lua
local visual = hit.entity and hit.entity:child(1)
local transform = visual and visual.transform
if transform then
    transform.rotation_degrees = {x = 0, y = 45, z = 0}
    transform.scale = {x = 1.2, y = 1, z = 1.2}
end
```

Eligible live Transform fields are writable in streamed and indexed scenes. An indexed visual can move, rotate, or scale while other placements keep sharing its mesh. Physics and movement drivers can own a Transform. An invalid local or combined world transform rejects the staged edit, including a change whose relative transform exceeds the precision of the shared indexed representation. Reads through the same live handle see its staged edits during the callback.

Use `target:set_translation(vector)`, `target:set_rotation_degrees(vector)` or `target:set_scale(vector)` when the target's permission may vary. Each returns `false` when the handle is gone, the Transform is reserved, or the value fails local validation.

The same component lookup works with a game's registered script fields. For example, the Showcase Patrol component exposes writable `speed` and computed, read-only `distance`. Each prefab copy has its own fields.

```lua
local mover = hit.entity and hit.entity:child(1)
local patrol = mover and mover:component("showcase/patrol")
if patrol and patrol.distance < 1 then
    patrol.speed = 3
end
```

In strict Luau, a literal registered component ID offers field completion, hover help and read-only checks. A failed callback discards its pending edits. Two paths editing the same Transform in one callback cause a conflict, including when one path is an Inspector-assigned reference. Other property conflicts are checked by field.

Use the same lookup with `zeph/movement-trail` for a placed entity or a member of a spawned prefab. The writable fields are `enabled`, `camera_facing`, `width`, `red`, `green`, `blue`, and `alpha`. Lifetime, spacing, break distance, and segment count are readable. Disabling a trail clears its path. Every copy reserves its authored segment count, including while disabled.

```lua
local marker = spawned:child(1)
local trail = marker and marker:component("zeph/movement-trail")
if trail then
    trail.enabled = true
    trail.width = 0.25
end
```

In project Rust, use `handle.component("zeph/movement-trail")` on a live handle or `entity.field("zeph/movement-trail", "width")` on an Inspector-assigned entity. A move, style update, or retirement takes effect for the targeted copy.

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

### Reading and changing an entity property

Bind a handle by component and field name at the top of an attached Luau script. Call `get` or `set` during an update. For example, this highlights an object when its scale changes, even with the mouse outside the viewport.

```luau
local size = property("zeph/transform", "scale")
local highlight = property("zeph/outline", "enabled")

return function(tick)
    if tick == 1 then
        size:set({x = 1.25, y = 1.25, z = 1.25})
        if highlight:get() ~= nil then
            highlight:set(true)
        end
    end
    return {}
end
```

For this example add an Outline and clear **Only on pointer hover**. A handle reads the attached entity, including values set earlier in the same update. A missing Outline reads as `nil`. An invalid write or a failed callback discards that tick's property changes. Stop and Play again to restore the authored values. Use `zeph-edit inspect-properties` to discover field IDs and their runtime access.

Transform exposes local translation, rotation in XYZ degrees and scale. The script movement range is −100 to 100 per axis. Spin owns rotation on spinning entities. Outline exposes enabled, width, the three linear color channels, pixelated edges and hover activation. Other Inspector properties have their own authoring and runtime capabilities.

### Looking up a property while typing

```luau
--- Controls the glow of this lamp.
--@property {"name":"warmth","label":"Lamp warmth","type":"number_slider","min":0,"max":3,"default":1}
return function(tick)
    if tick == 1 then script.warmth = 2 end
    return {}
end
```

Type `script.` inside a Luau update to list the fields declared on this script. Type part of a name and press Tab to complete it. Ctrl+Space reopens the list. Read a value with `local level = script.warmth`, or assign it with `script.warmth = 2`. Hover over the name for its description, access, type, default and range. The Inspector shows the same description. Use brackets for a field whose name is a language keyword, such as `script["end"]`.

In a Rust project script, choose **Insert → Entity properties** to add the `props` helper. Use `props::get("warmth")` and `props::set("warmth", props::Value::Number(2.0))`. The string argument supports completion and hover. Use `get_text` for text or configured entity and asset IDs, and `set_text` to change a string. Entity and asset references are configured through the Inspector or editing tools.

The qualified handle `property("zeph/script-properties", "warmth")` accesses the same live value. For a field on an engine component, use its component ID, for example `property("zeph/outline", "width")` in Luau or `entity_properties::get("zeph/outline", "width")` in Rust. Both arguments offer completion.

Put a Luau `---` or Rust `///` documentation comment directly above the declaration to supply its description. An explicit `"description"` in the declaration takes precedence.

### gameplay.outline

Attach a Luau Script and an Outline to the same Sprite or supported 3D visual. The fifth callback argument contains the current appearance, including when the Outline starts disabled. Return the fields you want to change. For example, this turns the character's outline amber for one second out of every two.

```luau
return function(tick, actors, speed, properties, gameplay)
    if gameplay and gameplay.outline then
        local lit = tick % 120 < 60
        if tick == 1 or gameplay.outline.enabled ~= lit then
            return {}, {outline = {
                enabled = lit, width = 4, color = {r = 1, g = 0.4, b = 0.03},
                on_hover = false,
            }}
        end
    end
    return {}
end
```

`width` ranges from 1 to 8. Color uses linear RGB in the range 0 to 1. `pixelated` selects stepped Sprite edges. `on_hover` restricts the visible contour to the pointed-at visual. To react to the cursor independently of a contour, use [gameplay pointer transitions](gameplay.md#react-to-a-pointer).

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

Read this fixed update's trigger events from 2D sensors, Box Trigger 3D and Bone Trigger 3D. `event.phase` is `entered`, `exited`, or `interacted`. Placed sensors report their authored ID in `event.trigger`. Spawned sensors report a session-local ID. Compare `event.trigger_entity` with the live prefab member to identify a copy. Trigger and actor handles can be `nil` if a participant has retired.

For example, set the Outline of a body that enters a crate scanner. Give the body an Outline component and clear **Only on pointer hover** so the script can control it.

```luau
return function(_, _, _, _, gameplay)
    if gameplay then
        for _, event in ipairs(gameplay.triggers) do
            if event.trigger == "scanner" and event.actor and event.phase ~= "interacted" then
                event.actor:set_outline_enabled(event.phase == "entered")
            end
        end
    end
    return {}
end
```

In a trigger scene the array is empty between events. Trigger connections apply their writes before scripts read `gameplay.values`. A trigger scene can supply this context without a declared gameplay variable.

### Spawning an assigned prefab

```luau
--@property {"name":"pickup","type":"prefab","default":null}

local instance
return function(tick)
    if tick == 1 then
        instance = world.spawn(script.pickup, {x = 0, y = 1, z = 0})
    elseif tick == 120 and instance then
        world.despawn(instance)
    end
    return {}
end
```

Choose a prefab from the project in the script component's **Pickup** field, or drop it from **Prefabs**. The assigned ID is optional and read-only during Play. `world.spawn` takes the prefab and the desired world position. It returns a handle to the instance's grouping root, or `nil` and a reason if the request is rejected. The root becomes available after the fixed update succeeds. The next update can read its local translation. Descendants keep their relative transforms and are removed together when `world.despawn` commits. Only the script that spawned an instance can remove it. Restart clears spawned instances, and Play leaves the saved hierarchy as authored.

A spawned pickup can have **Rigid Body 3D** with **Box Collider 3D**. In an XY scene it can use **Rigid Body 2D** with a solid box or circle collider. Spawned XY box and circle colliders also support fixed bodies and sensors. Physics starts after the spawn commits. A trigger's `actor` identifies the participating body. Keep the handle returned by spawn to remove the whole prefab. A natural exit in the same fixed update can still report a live actor. After removal, stored handles to the root and its body no longer resolve, and a pending exit can lack an actor.

Scripted prefabs support groups, cubes, static meshes, sprites and skinned models. Add **Sprite Animation** or select a skinned model's playback clip to start animation when each copy spawns. An inline or shared **Animation State Machine** can switch clips using action presses, gameplay variables and clip completion. Copies share the asset but keep their own playback state, which ends when the prefab is removed. Controller-driven transitions and skinned clip markers are currently available on authored entities. The streamed scene's existing vertex budget limits how many copies can be live at once.

Attach a **Luau Script** or **Rust Script** to a prefab member to give each copy its own script state. Set its properties on the prefab, including **Entity** fields that point to other members of the same prefab. Use a separate member for the script when physics owns the body transform. The script starts on the first fixed update after spawn. It stops when the branch is removed, and any prefabs it spawned are removed with it. Authored and spawned scripts share the scene's limit of 16 attachments per language.

Spawned Luau copies share bytecode compiled when Play starts. Each copy runs it in a fresh interpreter, so spawning a group skips native compilation on the fixed tick.

### Item lists

```luau
local items = gameplay.values["game/inventory"]
if type(items) == "table" and #items == 0 then
    return {}, {values = {["game/inventory"] = {{id = "relay-key", label = "Relay key"}}}}
end
```

An Item list is a read-only array under `gameplay.values`. Return a dense array to replace it or `{}` as the variable’s new value to clear it. Lists hold up to 4,096 records with unique lowercase IDs and labels of up to 64 printable ASCII bytes.

In both languages, an item may include an `icon` string such as `texture/supplies/beacon`. For a script-created item, reference a texture used by an authored Item list or an Image in the same UI document. This includes the texture in the project's assets for export. An unavailable icon leaves the row's label usable.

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

### entity_properties::get and entity_properties::set

Choose **Entity properties** from the Rust script editor's Insert menu. Use the same component and field IDs as an attached Luau script or the property inspector in `zeph-edit`.

```rust
use entity_properties::Value;

if tick == 1 && entity_properties::get("zeph/outline", "enabled").is_some() {
    assert!(entity_properties::set("zeph/outline", "on_hover", Value::Bool(false)));
    assert!(entity_properties::set("zeph/outline", "enabled", Value::Bool(true)));
}
```

In this example the attached entity stays highlighted after the pointer leaves. A missing property returns `None`. A rejected write returns `false` and leaves its value alone. A guest trap discards all pending writes for that tick. A normal return commits the accepted changes together after scene validation.

### entities::get

Declare an Entity using **Insert → Inspector property**, assign the target in the Hierarchy object's Inspector, then add **Insert → Entity references**. Use the resulting handle during fixed update.

```rust
if tick == 1 && let Some(door) = entities::get("door") {
    let opened = door.set_translation([0.0, 2.0, 0.0]);
    if opened && door.outline_enabled().is_some() {
        door.set_outline_enabled(true);
    }
}
```

The name selects the script's declared field. Assign a different door in the Inspector to reuse the same script. You can retain a handle across updates of the same script instance. An unset target returns `None`. A missing component returns `None` on read, and a rejected write returns `false`. Translation, rotation, scale and Outline have typed accessors. Motor and physics owners retain control of their transforms.

Use `field` for registered game components. Resolve the field during an update and retain it across ticks if you use it frequently.

```rust
if let Some(enabled) = entities::get("guard").and_then(|guard| guard.field("showcase/patrol", "enabled")) {
    enabled.set_bool(false);
}
```

The same API reads animation state and sets graph inputs on an assigned visual. Use **Insert → Entity references** to add `ComponentField` methods or update a generated copy already in your script. The buffer must fit the state name in UTF-8 bytes.

```rust
fn arm_if_idle() -> Option<()> {
    let target = entities::get("target")?;
    let mut name = [0; 128];
    if target.field("zeph/animation-state-machine", "state")?.text(&mut name)? == "Idle" {
        target.field("zeph/animation-state-machine", "armed")?.set_bool(true);
    }
    Some(())
}
```

### runtime_entities::cast_ray_3d

In Scripts, choose **Insert → 3D ray queries**. Call the helper during `update`.

```rust
use runtime_entities::{RayQuery3d, cast_ray_3d};

let ray = RayQuery3d::new([0.0, 1.0, 0.0], [0.0, 0.0, -1.0], 8.0);
if let Ok(Some(hit)) = cast_ray_3d(ray)
    && let Some(target) = hit.entity
{
    let local_position = target.translation();
    target.set_outline_enabled(local_position.is_some());
}
```

`Ok(None)` means the cast missed. `RayError` distinguishes an unavailable scene world from an invalid query. The hit and options use the same coordinates, collision masks, sensor behavior and handle lifetime as Luau. A missing target or Outline produces `None` on read or `false` on write. A trap discards the tick's pending writes.

### Runtime entity properties in Rust

Choose **Scripts → Insert → Runtime entity properties** to add or update the helper in your generated module. A handle from a ray, trigger or spawned prefab can access its local Transform, Outline, Animation State Machine and registered game-component fields. Use `set_translation`, `set_rotation_degrees` and `set_scale` for eligible local Transforms. A setter returns `false` when the handle is gone, the Transform is reserved, or the value is invalid. The fixed update validates the combined hierarchy before it commits the edits.

```rust
fn arm_if_idle(target: runtime_entities::RuntimeEntity) -> Option<()> {
    let mut buffer = [0; 128];
    if target.field("zeph/animation-state-machine", "state")?.text(&mut buffer)? == "Idle" {
        target.field("zeph/animation-state-machine", "armed")?.set_bool(true);
    }
    Some(())
}

fn speed_up(mover: runtime_entities::RuntimeEntity) -> Option<bool> {
    let patrol = mover.component("showcase/patrol")?;
    let distance = patrol.field("distance")?.number()?;
    Some(distance < 1.0 && patrol.field("speed")?.set_number(3.0))
}
```

`root.child(0)` resolves the first direct child in Hierarchy order after the prefab commits. A retired root, child or component lookup returns `None`. Successful input changes reach that visual's graph before it advances. A guest failure discards staged changes.

### Rust trigger events

Choose **Scripts → Insert → Trigger events**. Iterate within your fixed update. Placed sensors provide their authored ID and spawned sensors provide a session-local ID. The optional live trigger and actor handles work the same way as in Luau.

```rust
use runtime_entities::trigger_events::{self, Phase};

fn update_scanner() {
    for event in trigger_events::iter() {
        if event.trigger_id() == Some("scanner") && event.phase != Phase::Interacted
            && let Some(actor) = event.actor
        {
            actor.set_outline_enabled(event.phase == Phase::Entered);
        }
    }
}
```

Events last for one fixed update. A retained entity handle stays valid only for its original attachment and Play instance, and a retired entity remains invalid if its slot is reused.

### Prefab spawning

Declare an optional `prefab` property in the Rust comment header and set it in the Inspector. In **Scripts → Insert**, choose **Read property** for its generated reader and **Prefab spawning** for the shared `RuntimeEntity` helper.

```rust
//@property {"name":"pickup","type":"prefab","default":null}
use runtime_entities::{RuntimeEntity, prefab_spawn};

fn spawn_pickup() -> Option<RuntimeEntity> {
    let mut buffer = [0; 64];
    let prefab = read_pickup(&mut buffer)?;
    prefab_spawn::spawn(prefab, [0.0, 1.0, 0.0]).ok()
}
```

`prefab_spawn::spawn` returns `Result<RuntimeEntity, SpawnError>`. The construction, lifetime and retirement rules are shared with Luau. `prefab_spawn::despawn` returns whether the request was accepted.

### outline::get

```rust
if let Some(mut style) = outline::get() {
    style.enabled = true;
    style.color = [1.0, 0.55, 0.15];
    outline::set(style);
}
```

In **Scripts → Insert… → Outline settings**, add the helpers and call them from `update`. Read the attached entity’s Outline with `outline::get() -> Option<outline::Style>`. It returns `None` if the entity has no supported Outline. The style contains `enabled`, `width`, `color`, `pixelated` and `on_hover`. The latter two control Sprite edge sampling and pointer activation on supported visuals.

### outline::set

```rust
pub fn set(style: outline::Style) -> bool
```

Pass a width from 1 to 8 and three linear RGB channels from 0 to 1. The function returns `false` if the attached entity has no supported Outline or the style is invalid. A successful write is visible to later reads in the same update. Runtime changes take effect after the update succeeds and reset when Play restarts.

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

## WGSL

### surface

Define the project shader's entry function. Its output is linear RGB. Sprite cutout and depth are handled by the renderer.

```wgsl
fn surface(input: Surface, params: Params) -> vec3f {
    return input.color.rgb;
}
```

### Surface.color

Read the linear RGBA base color. The renderer combines the vertex color and sampled base texture before calling the function.

```wgsl
let base = input.color.rgb;
```

### Surface.uv

Read the surface texture coordinates. Offsetting or scaling them in a pattern makes marks follow the object.

```wgsl
let stripes = step(0.3, fract((input.uv.x + input.uv.y * 0.7) * 16.0));
```

### Surface.normal

Read a world-space unit normal. A Sprite with no world normal uses the positive Z direction.

```wgsl
let upward = max(0.0, input.normal.y);
```

### Surface.light

Read the renderer's directional light amount for this surface. Convert it to a hard light band with a threshold.

```wgsl
let band = step(0.6, input.light);
let color = mix(vec3f(0.04, 0.06, 0.15), input.color.rgb, band);
```

### Params

Declare named parameters in comments before the function. Their types are Float, Boolean and linear RGBA Color. Read the values through the generated Params fields. Each entity can follow the asset defaults or override them in the Inspector.

```wgsl
// @param threshold float 0.6
// @param hatching bool true
// @param ink color 0.04 0.06 0.15 1.0
fn surface(input: Surface, params: Params) -> vec3f {
    return mix(params.ink.rgb, input.color.rgb, step(params.threshold, input.light));
}
```
