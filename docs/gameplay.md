# Gameplay programming

Zeph3D supports Luau scripts, project Rust scripts compiled to WebAssembly, and Rust game code linked into the engine.

[Documentation](README.md) / [Zeph3D](../README.md)

## Choose Luau or Rust

| Choose | When it fits | Development loop |
| --- | --- | --- |
| [Luau](#use-luau-gameplay) | Start here for per-entity behaviors that fit the script API, such as a moving platform or a beacon with creator-tunable speed. Expose settings for individual entities in the Inspector. | Edit, save, and restart Play. The bundled Luau tools provide typed completion and diagnostics. |
| [Project Rust script](#build-a-rust-script-in-the-editor) | Use Rust for an entity behavior when you prefer Rust's compiler and language, and the bounded actor API covers what the behavior needs. The compiled script runs as a portable Wasm asset. | Install the Rust toolchain once, then use **Build & Play** in Scripts. The generated crate uses the fixed-update actor API for position reads and moves. |
| [Linked Rust game code](#write-gameplay-in-rust) | Use this for custom components and engine systems, such as a patrol system that queries and updates many entities. It gives your code access to Zeph3D's Rust APIs. | Register the component and systems and build your game's editor and player hosts with that code linked in. |

Pick by the API your gameplay needs and how often you expect to iterate. Measure the actual system in a representative scene before changing languages for performance.

In the **Scripts** dock, open **API Reference** to search Luau and project Rust bindings. Place the caret on an engine symbol and press **Ctrl+F1** to look it up. The same signatures and examples are in the [Script API reference](script-api.md).

WebAssembly is the compiled format for project Rust scripts. It lets the same module run in the editor and an exported player while the runtime controls its memory, work budget, and engine calls. Linked Rust is compiled into the host and can work directly with engine systems. Wasm and Luau have different startup, per-instance, and engine-call costs. Arithmetic-heavy work can behave differently from a script that makes a series of small engine calls. Profile release builds with comparable behavior before moving a hot path.

## Make a 3D crate fall

Press **F1** and search for **falling crate** to find this workflow in the editor. With a cube selected, the workflow opens its rigid-body setup.

1. In the **Hierarchy**, choose **Add root → Floor**, then **Add root → Cube**. Select the cube and set its **Transform → Translation Y** to `3` so it starts above the floor.
2. With the cube selected, choose **Add Component → Physics 3D → Rigid Body 3D**. Click **Add Box Collider 3D** in the Inspector to give it a collision shape. If the cube already has a Box Collider 3D, adding the rigid body is enough.
3. Press **F5**. The crate drops and comes to rest on the floor. Select it in the Play Hierarchy to see its world position and velocity. **Shift+F5** stops Play and returns the crate to its starting position.

The box uses the entity’s scale as its half extents. To make a crate with an offset mesh, put the body and collider on the parent and position the visual on a child. **Gravity Scale** on the body sets how strongly gravity pulls it. A value of `1` uses normal gravity and `0` removes gravity from that body.

## Make a finish marker

Choose **Add → Gameplay → Goal / Finish** in a [2D (XY) scene with a moving actor](editor.md#start-a-2d-scene) or a [3D scene with a Character Controller](editor.md#compose-a-controllable-character). Set the marker position and review the preview before choosing **Add Goal**. The setup shows the marker, trigger, goal state, HUD binding and Restart options. With no HUD, it creates a status label and a Pause page with Restart. With an existing HUD, choose an available label if you want to show the goal state and use **Add Restart to Pause** if you need a Restart button. The whole setup is one Undo step.

In 3D, a new goal starts three units ahead of the player in the direction the Forward action moves them at startup. The posts span that path. Check **Position** for obstacles or gaps in the floor. Setting up an existing marker keeps its position and rotation.

**New UI Document** shows the proposed HUD name. If the usual name is taken, the editor suggests a numbered name. If another file takes that name while the dialog is open, reopen **Goal / Finish** to review the next available name.

Choosing a **HUD status** label binds it to the goal in this scene only. If the scene inherits Project Default UI, this creates a scene attachment to the same document. Adding **Restart** changes the Pause page for every scene that uses the document. An existing Restart button stays in place.

If **Control hints** or a gameplay toggle can hide Restart, choose **Add another Restart to Pause** to keep a button available in either state. Both buttons can appear together. Check their placement in **UI Design**. If you keep only the conditional button, the finish message says **Finished!**.

Goal setup checks the starting and finishing messages against the HUD preview. If it warns that text may clip, check the label and its parent bounds in **UI Design**. Widen the label, choose a different label or use a smaller font. The warning leaves the shared layout unchanged. Check both messages again in Play at the intended resolution.

If a label is missing from the picker, check **Hidden** on the label and its parents in **UI Design**. A **conditional** label can depend on a section, a script, control hints or a gameplay toggle. To change or remove the binding on a linked label, select it in **UI Design** and open **Gameplay text**. Choose **Static text** and **Apply binding** to restore its authored text in this scene.

A new 3D goal defaults to **Two posts**. Expand **Goal** in the Hierarchy to edit **Left post** and **Right post** independently. Moving a post changes the appearance. Move or scale **Goal** to change the trigger and both posts together. Choose **Cube** in the setup sheet for a single solid-looking marker.

A new 2D marker comes with a box sensor that responds to a moving 2D body entering it. A 3D marker gets a **Box Trigger 3D**. In **Trigger events**, its **Actor scope** starts at **Scene Character Controller only** and follows the scene's current controller. In Play, move to the marker to update the goal state. When Restart is available, **Pause → Restart** returns the actor to its starting point and rearms the finish.

To use a suitable entity you already placed, select it and choose **Set up as goal…** in the Inspector. Select the marker in the Hierarchy to edit its transform, appearance and **Trigger events**. Edit the initial goal text in **Scene Settings → Gameplay variables** and its label or Restart button in **UI Design**.

Existing goals made with **Make Finish Marker** still work. If an older 3D goal uses a scene Character Trigger, find it under **Scene Settings → Character → World colliders**. Select the marker to edit the connection in **Trigger events**.

## Make a 2D goal with a sensor

1. In a [2D scene](editor.md#start-a-2d-scene), give the goal entity a **Box Collider 2D** or **Circle Collider 2D** and enable **Sensor**.
2. Add a Text variable called `finish_status` in **Scene Settings → Gameplay variables**. Set its initial value to an instruction like “Reach the goal.” Bind a [HUD label](runtime-ui.md#bind-a-hud-label-to-gameplay) to that variable.
3. Select the goal entity. Under its collider's **Trigger events**, choose **Add connection**. Select **On enter**, choose `finish_status`, and enter the new text, such as “Goal reached.” Choose **Apply connections** and try it in Play.

**On exit** runs when the body leaves. **Once per Play** limits a connection to its first matching event. Restarting restores scene variable defaults and rearms the connections.

To handle the overlap in Luau, attach a script to a separate Group and replace `entity-4` with the goal's ID. This example uses an Integer variable named `finished` with an initial value of 0.

```luau
return function(_, _, _, _, gameplay)
    for _, event in ipairs(gameplay.triggers) do
        if event.trigger == "entity-4" and event.phase == "entered" then
            return {}, {integers = {finished = 1}}
        end
    end
    return {}
end
```

## Add a character trigger

1. Make a root entity for the trigger volume and set its position, rotation, and scale. The character collider uses an oriented box with the absolute scale as its half extents.
2. Open **Scene Settings → Character**. Use **Manage collision layers…** to create named layers. Under **World colliders**, choose **Add collider** and pick the entity. Enable **Trigger**, set its **Membership**, and include that layer in the **Trigger mask**.
3. Choose **Apply character** and enter Play. Expand **Character** to see overlapping trigger IDs. Press the project's Interact action while inside the volume to report an interaction.

The character capsule tests triggers after each 60 Hz simulation step. A trigger reports `entered` and `exited` as overlap changes. Interact reports `interacted` for the admitted volumes overlapping the character at that step. Respawns report overlap changes and discard the Interact input for that tick. Trigger volumes allow movement, camera sweeps, and line-of-sight checks through them.

The editor's `inspect_play_frame` and the player's input replay report the character's current `overlapping_triggers` and latest step's `trigger_events`. Each event contains the trigger entity ID and its phase. Linked Rust hosts can read the same character snapshot.

### Connect a trigger to a HUD label

To make a 3D trigger, select an existing Hierarchy entity and choose **Add Component → Box Trigger 3D**. Its transform sets the box placement and half extents. **Trigger events → Membership** lets you choose named layers. A scene Character Controller detects it through its **Trigger mask** and supports **On interact**. A Character Motor 3D detects Enter and Exit on every selected layer when the trigger's **Actor scope** admits it.

1. Define a variable under **Scene Settings → Gameplay variables**. Bind a [HUD label](runtime-ui.md#bind-a-hud-label-to-gameplay) to it.
2. Select the trigger entity in the Hierarchy and in **Inspector → Trigger events** choose **Add connection**.
3. Pick **On enter**, **On exit**, or **On interact**. Select the variable and choose its new value. For an Integer you can also choose **Add** and enter a positive or negative amount.
4. Choose **Once per Play** for a pickup or checkpoint that should only count once per session. Choose **Apply connections**, save, and try it in Play.

The Third Person course's start and finish pads each add 1 to `score` on entry, once per Play. The HUD count comes from `score`. Entering a pad again keeps its existing count. Connections execute in trigger event order before the fixed-update scripts read the variables. Each trigger event can have one action per variable, and Integer addition clamps at the signed 32-bit limits.

### React to triggers in Luau

Create a **Third Person** project and select either gold pickup in the Hierarchy. In the Inspector, its Luau Script uses `script/collect-pickup` and exposes the trigger entity ID. Both pickups use the same source to hide their visual when collected. Their [trigger connections](#connect-a-trigger-to-a-hud-label) update the pickup counter, and **Course Objective** updates the route hint.

Open **Scene Settings → Gameplay variables**. Enter a stable name such as `score`, choose **Integer**, **Number**, **Toggle**, or **Text**, and set the initial value. To change the starting value, edit it and choose **Apply**. Remove any HUD bindings and trigger connections before deleting a variable they use.

Declaring a variable enables the fifth argument to entity Luau fixed updates. `gameplay.triggers` contains the events for that update. `gameplay.values` contains the current values. Both are read-only.

Return movement in the first result as usual. An optional second result can write a declared value of the same type or change the visibility of the attached entity and its children. The script keeps running after hiding its entity. A fresh Play session restores the authored values and visibility.

```luau
local collected = false
return function(tick, actors, speed, properties, gameplay)
    if not collected then
        for _, event in ipairs(gameplay.triggers) do
            if event.trigger == properties.trigger_id and event.phase == "entered" then
                collected = true
                return {}, {visible = false}
            end
        end
    end
    return {}, nil
end
```

Integers are signed 32-bit values. Number accepts finite double-precision values. Toggles use booleans. Text accepts up to 64 printable ASCII characters. Each script sees the writes from earlier attachments on the same tick. The runtime validates both results before applying their writes. The Luau tools provide `ZephGameplayContext` and `ZephGameplayWrites` types. `gameplay.integers` and the `integers` write field access Integer variables.

### Build a sentry from reusable behavior states

Open [Sentry Survey](../projects/showcase/sentry-behavior.project.json) in the editor and press **F5**. Use **WASD** to reach both orange signal pads. Each sentry moves over to investigate its own pad and the HUD shows when it becomes alert. Once both have reported in, reach the green exit. **Pause → Restart** resets the survey and both sentries.

Expand **West Sentry** and **East Sentry** in the Hierarchy. Both are instances of the same prefab and their **Luau Script** fields point to the same [sentry behavior script](../projects/showcase/assets/script/sentry-behavior.luau). Each instance picks its own **Signal pad** and writes its own state text and visited toggle. Change an instance’s **Investigation offset** or **Alert ticks** in the Inspector to give it different behavior.

To reuse the pattern, give each sentry its own Text variable starting at `Patrol` and Toggle starting off in **Scene Settings → Gameplay variables**. On the entity with the script, pick a trigger and enter those two variable names. Bind a HUD label to the Text variable. Keep the trigger and sentry on separate entities. The script controls the sentry’s local translation, and the Character Controller handles the player’s collision with the room.

### Author gameplay states in the Inspector

To try a character animation, select its skinned visual in the Hierarchy and choose a clip under **Visual > Animation playback**. Clip and loop changes take effect immediately. For idle and walk, assign the two clips in **Character Controller > Locomotion**. To customize those transitions, choose **Switch to Animation State Machine** on the visual.

The automatic Play camera orbits the controlled actor. Hold the right mouse button and drag to look behind the character. **Facing > Face movement** turns the actor as it moves. If imported art faces backward during movement, place the visual on a child and rotate that child around Y so its front points along the actor's local −Z.

### React to a pointer

For a visible hover highlight, select the entity that owns the visual, choose **Add Component > Outline** and enable **Only on pointer hover**. Click the color swatch and choose a color. Press **F5** and move the pointer over the character. The outline follows its animated pose. Clear the hover option for a persistent contour. A foreground object covers the highlight, and menus that own pointer input take priority. You can also read and change the component from a [Luau script](script-api.md#gameplayoutline) or a [Rust script](script-api.md#outlineget).

A **Gameplay State Machine** can run on any ordinary Hierarchy entity, including a door with no movement components. Name your own states, such as `Locked` and `Open`, and choose what triggers each transition. Add an **Animation State Machine** to the visual when you want to switch clips. Jump is a separate, optional setting on the 3D Character Controller.

To show a character name under the mouse, add a **Gameplay State Machine** to the entity that displays the character. Make two states, such as `Hidden` and `Showing name`. Set the forward transition to **Pointer over this entity** and the return transition to **Pointer outside this entity**. Use **State output** or **Add entry write** to update a Text variable, then bind a HUD label to it. The same shared graph can be assigned to several actors. Outline and Character Controller are optional.

The pointer tests the current game view. A closer object or terrain can cover a target, Sprite texture holes let the pointer through, and menus and scrollable UI take priority. For a mesh with an alpha-masked material, the hit area follows its triangles, including gaps painted into its texture. A mouse held still can enter or leave when the camera or an object moves.

Choose **Add Component → Gameplay → Pointer Area** to size the target independently of the art or to make a hotspot on an empty entity. Enable **Planar** for a rectangle in the entity's local XY plane, or set Width, Height and Depth for a box. The area follows the entity and its parents. A foreground visual or terrain can cover it. The component is used for picking and has no physics body or sensor.

To receive the same changes in a script, turn on **Scene Settings → Script input → Visual pointer events**. Both Luau and project Rust receive the exit of the previous target before the enter of the new one. HUD controls that capture the cursor clear the world target. [Script examples](script-api.md#visual-pointer-events)

In a new **Third Person** project, select **Course Objective** in the Hierarchy to see a working example. Its transitions watch the pickup counter, and its **State output** supplies the HUD hint. Rename a state and apply the edit to change that hint in Play.

Open [Sentry Survey - State Machines](../projects/showcase/sentry-state-machines.project.json) and press **F5**. Visit both orange pads, wait for both sentries' reports, then reach the green exit. Select either sentry in the Hierarchy to see its gameplay state and time in that state. **F6** pauses or resumes Play. While paused, **F7** advances one fixed tick. If the game loads another scene, the Hierarchy and Inspector follow it. **Shift+F5** returns to the scene you were editing.

Open [Sentry Switchyard](../projects/showcase/sentry-switchyard.project.json) for two prefab sentries with collision-aware 2D movement and sprite animation. Use **WASD** to walk the green operator onto both recall pads and bring both sentries home. **Pause → Restart** resets the yard. Character sprites are from Kenney's New Platformer Pack (CC0).

1. Select an ordinary entity and choose **Add Component → Gameplay State Machine**. The **Author a Gameplay State Machine** result in **F1** can open the same picker. Name the first state, add any others, and choose the **Starting state**.
2. Add a transition from one state to another. Choose a **Sensor event**, **Elapsed ticks**, **Variable equals**, or **Action pressed** condition. Add conditions to require them together. The first matching transition from the current state wins. Elapsed ticks run at 60 per second.
3. Use **State output** to write the state's name to a Text variable when the state starts. **Add entry write** sets other declared gameplay variables at the same time. A HUD label or an Animation State Machine can read those values. A later write to the same variable takes precedence.
4. Choose **Apply behavior machine** and test in Play. For reuse, save the branch as a prefab before adding scene-specific sensor references, or include the sensor in the prefab. Placed copies maintain independent state and timers. Configure each copy's sensor and output bindings as needed.

Use **Move to offset** or **Ping-pong** for local movement on a visual branch. A machine with only **Hold** states can live directly on a trigger, as the exit rule does in the sample.

### Select world objects with a keyboard or controller

In **Project → Input Map**, make three named actions with **Gameplay** bindings for Next, Previous, and Activate. Give each action a keyboard binding, a controller binding, or both. For example, bind Page Down and D-pad Right to Next, Page Up and D-pad Left to Previous, and Enter and gamepad X to Activate. In **Scene Settings → World Selection**, assign those three actions and apply the settings.

Add **Gameplay → World Selectable** to each target in the Hierarchy. Lower Order values come first when moving forward. Give targets different Order values when their order matters. Next and Previous wrap around the eligible targets. The first navigation press chooses a target and Activate acts on that target. Hidden branches are skipped. The game menu takes input priority.

Use **World focus on this entity**, **World focus off this entity**, or **World selection activated** as gameplay state-machine conditions. To add custom feedback or actions in Luau or project Rust, read the [focused and activated entities](script-api.md#world-selection). World Selectable works on empty entities and on visuals in XY and 3D scenes.

### Use player input in gameplay states

1. Select the Character Controller actor in 3D or a 2D actor with **Character Body 2D**, a solid collider and **Top-Down Movement**. Add a **Gameplay State Machine** to the same entity.
2. Set a state such as `Free move` to **Player input** and choose it as the **Starting state**. Set a state such as `Locked` to **Hold**. Add a transition into `Locked` on an action press or sensor event and a transition back on a timer or action. Choose **Apply behavior machine**.
3. In Play, hold a Move key and trigger `Locked`. The next movement tick uses **Hold**. Returning to `Free move` resumes the held input through the actor's current movement settings. In 3D, this includes **Camera yaw** when selected and leaves gravity, Jump, Interact and Reset under their existing settings.

When a graph has a movement state, **Hold** requests zero planar movement for that actor. A logic-only graph with no movement states leaves input routing to the controller or body. Choose **Move with 2D body** or **Move with 3D motor** to use an authored world direction while retaining collision.

### Request a motor action from a state

1. Select the 3D actor in the Hierarchy and enable **Jump** on its **Character Controller** or **Character Motor 3D**. For a Character Controller, set **Jump source** to **State Machine** to route takeoff through its graph. **Input Map** uses the direct Jump binding.
2. Add a **Gameplay State Machine** to the actor. Create a state such as `Vault` and choose **Motor action on entry → Jump**. Add a transition into it from an action press, sensor event, or another gameplay condition. Choose **Apply behavior machine**.
3. Test in Play. Entering `Vault` requests one jump on the next movement tick. The motor checks that Jump is enabled and the actor is grounded. An airborne request expires on that tick. Add a transition back to the starting state if the game should allow another request.

The jump request is independent of the state's planar movement setting and the visual's animation clips. A shared Gameplay Graph issues actions to the actor it is attached to. Each actor uses its own motor settings.

### Move a 2D body from gameplay states

1. In a [2D (XY) scene](editor.md#start-a-2d-scene), select the actor in the Hierarchy and add **Character Body 2D**, **Top-Down Movement**, and a **Box Collider 2D** or **Circle Collider 2D** on the same entity. Enable the body and leave **Sensor** off. Set the actor's speed in **Top-Down Movement**.
2. Add a **Gameplay State Machine** to the body entity. Set a moving state's **Movement** to **Move with 2D body** and enter its world **X** and **Y** direction. The combined direction length can be at most 1. For example, X = 1 and Y = 0 moves toward world +X at full speed. X = 0 and Y = -0.5 moves toward world -Y at half speed.
3. Use **Hold** for stopped states, add transitions, and choose **Apply behavior machine**. A graph with a **Move with 2D body** state supplies movement for that body. Choose **Player input** in any state that should use the project's Move actions. Use a separate visual entity for local offset effects.
4. Put a solid collider on an obstacle and press **F5** to test. The body obeys collisions, and a sprite's **Animation State Machine** can use **Movement speed** to switch between walking and idle based on the resolved movement. A prefab copy can run its own state transitions and stop at its own obstacles. Use **Pause → Restart** to replay from the authored starting state. Save, reopen, and use a **Checked** export to test the saved scene outside the editor.

### Reuse a gameplay state machine

1. On a working inline **Gameplay State Machine**, open **Save as shared gameplay graph**, enter a name, and choose **Create Shared Gameplay Graph**.
2. Select another Hierarchy entity. In **Assets → Gameplay Graphs**, find the graph and choose **Assign to selected** to open its binding controls in the Inspector. If the entity already has a Gameplay State Machine, you can also choose or drop the graph on **Source**.
3. Map each sensor and gameplay variable to the targets for this actor, then choose **Apply bindings**. **Revert bindings** discards your draft.
4. Use **Shared graph definition** to edit the states and transition rules for every actor using that graph. Each actor keeps its own current state and elapsed time. To make a local variation, choose **Inline** under **Source** and **Make inline copy**.

A graph uses the source machine's sensor and variable references as binding names. Pick sensors that support the graph's trigger phase and variables of the indicated type. To use a state with motor movement, give the actor the corresponding movement components first.

Open **Shared graph definition → Binding slots** to add a sensor or typed variable slot. Use the slot in a transition, state output, or entry write. **Affected bindings** shows where to assign the new targets. **Apply shared graph** records the rules and assignments in one undoable edit. Removing a slot's last use drops its assignments. For prefab definitions, pick a sensor inside the prefab and enter the gameplay variable name used by the scenes that place it.

### Move a 3D actor from gameplay states

Open [Sentry Outpost](../projects/showcase/sentry-outpost.project.json) and press **F5**. Watch one sentry stop at a barrier while the other patrols. Use **WASD** to visit both orange pads, then reach the green exit. **Pause → Restart** resets the outpost.

1. Select the moving actor in the Hierarchy and add **Character Motor 3D** and **Gameplay State Machine** on the same entity. Place its skinned visual on the actor or a child. With **Shape → Capsule**, choose **Fit Capsule to Visual** to set the height and feet offset from the body. With **Shape → Box**, set **Width**, **Height**, and **Depth** to the full collision dimensions along the world X, Y, and Z axes. The box stays upright and aligned to the world axes as the visual turns.
2. Set a state's **Movement** to **Move with 3D motor** and choose a world direction in **X** and **Z**. For example, X = 0 and Z = −1 moves toward world −Z at full speed. A direction up to length 1 scales the motor speed. **Hold** stops horizontal motion and keeps gravity active.
3. Use terrain or add **Box Collider 3D** to floor and wall roots. The box uses the entity's position, rotation and scale as its center, rotation and half extents. A separate player **Character Controller** can use the same surfaces.
4. Choose **Apply behavior machine** and test in Play. An **Animation State Machine** on the visual can use **Horizontal speed** to show idle when the motor hits a wall. Save the actor branch as a prefab to place independent copies under fixed parent transforms.

Scene Character triggers respond to the player. Character Motors resolve against the scene's solid surfaces.

### Play a scripted camera shot

Open the [Chest Reveal sample](../projects/showcase/chest-reveal.project.json) and start Play. Press **E** to reveal the chest and turn the scout toward it while the camera moves in through three authored keys. Press **E** again to ease back early from the current view. Movement and orbit resume when the camera returns to the live follow view.

In your scene, save a perspective view with **Scene** display, then enable **Allow Luau camera shots** in **Camera Settings**. Use the camera ID shown beside the view name. The optional `face` value can come from an [Entity property](script-api.md#entity-property), which gives the designer a target picker in the Inspector. [Luau camera commands](script-api.md#gameplaycamera)

### Share a value across scenes

Open **Project Settings → Game Variables** and add `score` as an Integer. Choose `game/score` when binding a HUD label, button action, or trigger connection. The `game/` prefix lets a scene declare its own `score` independently.

In Luau, read the current value from `gameplay.values`. The second result contains the update.

```luau
local score = gameplay.values["game/score"]
return {}, {values = {["game/score"] = score + 1}}
```

In a project Rust script, use `gameplay::integer("game/score")` and `gameplay::set_integer("game/score", new_score)`. Game variables carry across scene starts and restarts. A Gameplay State Machine can update them through its starting state's output or entry writes. Scene variables take their new scene's starting values. Starting Play or opening the standalone game initializes both scopes from their authored defaults before machines run their starting writes.

### Save and load game variables

Open **Project Settings → Save Slots**, enable save slots, and choose which Game Variables a slot should store. Give each slot a unique ID such as `checkpoint` or `backup`, then choose **Apply save slots**. The save version identifies compatible game data. Increase it when a release should reject older slot data.

In **UI Design**, select a button on Pause or a named page. Under **Behavior → Action**, choose **Save slot** or **Load slot** and select the slot. Save the project to include the configuration and buttons in a Checked export. A new session starts with defaults until the player chooses Load.

Loading restores the selected variables and updates their HUD bindings in the current scene. The current scene, character state, gameplay state machines, scene variables, and other Game Variables keep their live values. Missing, damaged, or incompatible data leaves the game state intact. Standalone saves use the local player's game-save directory and the project's stable ID, so moving a package keeps its slots. Editor Play uses a separate directory for testing.

### Read a project input action

In **Project → Input Map**, add `signal_beacon` and give it a Gameplay binding. Add a project Toggle named `relay-fired` if you want to try the example. Attach this Luau script to an entity and press the binding in Play or the exported game.

```luau
return function(tick, actors, speed, properties, gameplay)
    local signal = gameplay and gameplay.actions[1].signal_beacon
    if signal and signal.pressed then
        return {}, { values = { ["game/relay-fired"] = true } }
    end
    return {}
end
```

The four Luau player tables are read-only. An action appears when it is held, pressed, or released during that fixed tick.

In project Rust, choose **Insert… → Input actions** in Scripts. With the same project Toggle declared, also insert **Gameplay variables** and add this to your fixed update.

```rust
if input::action(1, "signal_beacon").pressed {
    gameplay::set_toggle("game/relay-fired", true);
}
```

Both languages read the current fixed tick's gameplay actions for player slots 1–4. A short tap or wheel pulse can set both `pressed` and `released` on the same tick. Menu input is unavailable through these script APIs. Use the name from Input Map, such as the built-in `jump` or your own `signal_beacon`. Keep that name when rebinding so scripts and action recordings continue to refer to the same action. [Rust input reference](script-api.md#inputaction)

For variable-speed movement, aim or charging, read `action.strength` in Luau or `input::strength(1, "signal_beacon")` in Rust. The value ranges from 0 to 1. Sticks and triggers report their current position beyond the dead zone. A held keyboard, D-pad or other digital binding contributes full strength. When multiple inputs hold the same action, the strongest value wins.

### Let players record a binding

Open the [Beacon Station project](../projects/showcase/player-controls.project.json) and run it externally, or try its Checked export. Open **Pause → Controls**, select **Signal beacon**, and choose **Change binding**. Press a key or chord, use a mouse button or wheel direction in the prompt, or start a touch in the prompt and tap or drag and release. On Windows and Linux, select a gamepad row to record a button, trigger, or stick direction. Escape cancels capture. Gamepad Back also cancels while capturing a gamepad row.

A successful change takes effect immediately and persists in the player's local controls preferences. A bound Tap sends one press and release when the contact lifts. **Restore defaults** clears the player overrides. Pause navigation keeps its authored bindings. Escape, Tab, and Shift+Space are reserved in the player capture flow. The player reports conflicts and keeps the current binding if it cannot save a change. For a portable configuration, `--player-settings local.json` puts controls in `local.json.controls.json`.

For a scene without local UI, select **Attach UI…** in the Hierarchy, choose **HUD with Controls**, then select **Create & Attach**. The starter adds a HUD Pause button and a **Pause → Controls** page. Edit the widgets in UI Design and save the project. **Run current scene externally** to try capture, cancellation and Restore defaults before exporting. The in-editor UI preview shows the layout. The standalone player fills the binding list and stores the player's changes.

To add Controls manually to an existing Runtime UI document, create a named modal page with an unbound Item list, a status label with room for mouse capture, and buttons using `controls/capture` and `controls/reset` as their Host Action IDs. Set `runtime_ui.player_controls` to the page name and the `bindings` and `status` widget IDs, as in Beacon Station. The page requires the modal policy that pauses simulation and captures pointer, navigation, and gameplay input. The fixed local duel layout retains its authored controls.

### Author shared items, quests and dialogue

Open **Project → Project Settings → Gameplay Catalog**. Choose **Items**, **Quests**, or **Dialogue** and search by name or ID. Dialogue also matches the speaker and line text. To create a record, enter a stable lowercase ID, add the entry, then fill in its fields. Quests can link to a required item and a dialogue entry. Open a link picker and type a name, ID, or part of a dialogue line to narrow the targets. Use **Apply catalog** to validate all edits together, then save the project.

A dialogue entry can link to a next line and offer up to eight player choices. Use **Add choice**, enter its label, and select a destination dialogue. Move choices up or down to change the order presented to scripts. Keep each choice ID stable so gameplay can recognize it after a label or order change. Update affected links before deleting a destination dialogue or required item.

The catalog has room for 4,096 records total. Changing a name, objective, or line keeps its ID and incoming links. Play and Checked exports carry the same authored catalog. In Luau fixed updates, use the read-only `gameplay.catalog` lookups.

| Lookup | Record fields |
| --- | --- |
| `item(id)` | `id`, `name`, `description` |
| `quest(id)` | `id`, `title`, `objective`, optional `required_item` and `dialogue` IDs, and a 1-based `stages` array |
| `dialogue(id)` | `id`, `speaker`, `text`, optional `next` ID, and a 1-based `choices` array with `id`, `label`, and `next` on each row |

An absent catalog or a missing record returns `nil` at its respective lookup. A dialogue with no choices returns an empty choice array. Keep the player's current dialogue and quest state in gameplay variables.

Open [Relay Briefing](../projects/showcase/gameplay-catalog.project.json) and choose **Ask for directions** or **Ask about the fuse**. The [Luau script](../projects/showcase/assets/script/quest-catalog.luau) uses the selected row ID to follow the authored destination. Its HUD uses an Item list for replies, so use labels of up to 64 printable ASCII bytes in this example.

For a project Rust script, choose **Scripts → Insert… → Gameplay catalog**. The helper reads the same authored records into a reusable buffer during fixed update. [Rust catalog reference](script-api.md#catalogitem)

### Add quest stages

In **Gameplay Catalog → Quests**, select a quest and choose **Add stage**. Give each stage a stable ID, a description of the objective, and a completion signal. Select a required item when the stage depends on equipment in the player's inventory. A quest can have up to 16 stages. The order in the Catalog determines the order read by scripts.

Luau reads each row as `id`, `objective`, `signal`, and optional `required_item`. A quest with no stages returns an empty array. The game can compare the current stage's signal with an incoming UI signal, confirm any required item, and update the stage ID and completion flag in Game Variables. Save Slots can store those variables alongside the inventory. Keep saved stage IDs stable and advance the save version when a catalog change makes older saves incompatible.

Open [Relay Repair](../projects/showcase/relay-repair.project.json) and accept the repair job at camp. Take the fuse, use **Travel and saves** to reach the ridge, install the fuse, and return to report the repair. The same menu can save the current stage and equipment and restore them after reopening the game. The [quest script](../projects/showcase/assets/script/relay-repair.luau) shows the signal and inventory checks.

### Keep an inventory or quest list

Add an **Item list** variable in Scene Settings or Project Settings. **Edit items** lets you add, rename, reorder, or remove records. Choose **Use list**, then apply the variable edit. Keep an item's ID stable when you change its label. Each list holds up to 4,096 records with distinct lowercase IDs and labels of up to 64 printable ASCII bytes.

In Luau, read the ordered records from `gameplay.values`. Return a new array to change the list. The existing rows can be reused in the returned array.

```luau
local inventory = gameplay.values["game/inventory"]
local nextInventory = {}
for i, item in ipairs(inventory) do
    if item.id == "relay-key" then
        return {}, nil
    end
    nextInventory[i] = item
end
nextInventory[#nextInventory + 1] = {id = "relay-key", label = "Relay key"}
return {}, {values = {["game/inventory"] = nextInventory}}
```

For a project Rust script compiled to Wasm, **Insert… → Gameplay variables** supplies `items_json_len`, `items_json`, and `set_items_json`. The JSON value uses `{"items":[{"id":"relay-key","label":"Relay key"}]}`. Pass an empty `items` array to clear the list. Reads use an output buffer and writes accept up to 1 MiB. Duplicate or invalid IDs reject the update.

Display the records with an [Item list widget](runtime-ui.md#show-an-inventory-or-quest-list). Bind its **Selected ID** to a Text variable to let gameplay react to the chosen item.

### Control a named UI widget

In **UI Design**, select a widget and enter a **Script name** under **Scripting** in the Inspector. Use a name such as `inventory-panel`, which starts with a lowercase letter and can include digits, hyphens, and underscores. A name is unique in the scene's UI attachment. Scenes using the same inherited attachment can use the same names. Each scene starts from the authored **Hidden** and **Disabled** values.

An attached Luau script can read the widget through its fifth callback argument. Return changes in the second result. This example opens an inventory panel when the project Toggle `inventory-open` is on.

```luau
return function(tick, actors, speed, properties, gameplay)
    local panel = gameplay and gameplay.ui["inventory-panel"]
    if panel then
        local open = gameplay.values["game/inventory-open"] == true
        return {}, { ui = { ["inventory-panel"] = { visible = open } } }
    end
    return {}
end
```

In a project Rust script, choose **Insert… → UI widget access** to add typed helpers. The read helpers return `None` for an unknown name. Use a read to check whether a shared script's target exists before writing it.

```rust
if ui_widgets::enabled("equip-button").is_some() {
    ui_widgets::set_enabled("equip-button", false);
}
```

Scripts read and change the widget's own flags. Page, parent, gameplay bindings, and built-in menu visibility still apply. An invalid widget write faults the update and discards all of its pending changes, including actor movement.

### Handle a UI signal

Set a button's action to **Emit UI signal** and name the signal. Luau receives ordered activation events in `gameplay.ui_events`. For example, this logic can run inside the fixed-update callback.

```luau
for _, event in ipairs(gameplay.ui_events) do
    if event.kind == "activated" and event.name == "confirm-deploy" then
        return {}, {ui = {["deploy-button"] = {enabled = false}}}
    end
end
```

In Rust, **Insert… → UI widget access** includes `ui_widgets::activation_count()` and `ui_widgets::activation_name(index, &mut buffer)`. Use a 64-byte buffer to read the longest signal name. Indices start at zero for each update.

Each attached script receives the same batch on the next fixed update. Paused pages keep the latest 32 activations until simulation resumes. Starting another scene or restarting the current scene clears its pending signals.

## Build a Rust script in the editor

1. Select an entity and choose **Add Component → Rust Script → Rust Script…**. Name the script and choose **Create Script**. The editor creates the project crate under `source/rust/<name>/` and opens its `src/lib.rs` in Scripts.
2. Select **Build & Play**. The editor saves the source, runs Cargo in the background, and attaches the compiled asset. The starter moves the selected entity along X. Stop Play, change the speed in the source, and select **Build & Play** again.
3. Use **Build Output** at the bottom of Scripts for compiler messages. Select a linked file, line, and column to jump to the source. When a rebuild fails, you can still start Play with the last successful artifact. Save the project to keep the attachment. Export picks up its compiled `plugin/<name>` asset.

**Rust Tools** uses rust-analyzer to complete names from Rust modules in the same generated crate and report source diagnostics in **Problems**. Press **Ctrl+Space** for suggestions or **Tab** to accept an inline suggestion. Bundled tools start when you open Rust source. To use a local language server, install the `rust-analyzer` component and select **Enable Rust Tools**, or set `ZEPH_RUST_ANALYZER` to the absolute server path. File-local completion is available when Rust Tools is off. Continue to use **Build Output** for compiler errors.

With Rust Tools enabled, hover over a symbol to see its signature and available documentation. **Ctrl+click** a symbol or place the caret on it and press **F12** to go to its definition in the managed Rust crate. The editor opens the source module in Scripts when the definition is in another file.

Rust Tools uses the installed `rust-src` component for `core` completion. Open the crate entry point or another `.rs` file under `src/` from **Files**. Unsaved edits in an open module are available to Rust Tools while you work in other files in its crate. **Build** and **Build & Play** save the crate’s open files before compiling.

With a Rust file open, choose **New Module…** in the toolbar or the script’s **File** menu. For example, enter `movement` to open `src/movement.rs` and add `mod movement;` to `src/lib.rs`. If `lib.rs` has a draft, **Save lib.rs & Create** saves that draft with the declaration. Drafts in other files stay open.

Use **Ctrl+K** to find a module by filename or path. **Ctrl+Shift+F** searches Rust source, including open drafts, and opens the matching file at the result line.

Use **Insert…** or **Alt+Enter** for the fixed-update module or helper functions that read and move the attached actor.

The authoring workflow requires Cargo on PATH and Rust's `wasm32-unknown-unknown` target. Install the target once with `rustup target add wasm32-unknown-unknown`. Zeph3D's Wasm-enabled editor and player run the built script without Cargo. The generated crate uses the bounded WebAssembly actor API below. In an attached script, actor handle `1` is the entity's local translation. Each attachment has its own guest state.

Incremental compilation is off by default. **Editor Preferences → Scripts → Incremental Rust builds** opts your workspace into keeping additional compiler files for faster rebuilds.

### Expose Rust properties in the Inspector

1. In Scripts, choose **Insert… → Inspector property** and add a name, type, and default.
2. Choose **Insert… → Read property**, select the declaration, and insert its typed Rust helper. Call it from `update`. For example, an Integer Slider named `wave_count` gives you `read_wave_count() -> i32`.
3. Select **Build** to attach the compiled script and update its Inspector fields. Set overrides on the entity, then use **Play** to try them. Save the project to keep those overrides.

In `src/lib.rs`, start each declaration with `//@property` before the first Rust item or `#![...]` attribute. The editor highlights keywords, keys, and values in property declarations for both languages. Compiled Wasm carries the Rust declarations into exported games.

```rust
//@property {"name":"wave_count","type":"integer_slider","default":3,"min":1,"max":12}
//@property {"name":"offset","type":"vector3","default":[0,1.5,0]}
#![no_std]
```

### Use gameplay variables from a Rust script

1. Declare the values in **Scene Settings → Gameplay variables** or **Project Settings → Game Variables**. Use the same names in Rust, in Luau, and when binding a HUD label. Prefix project-wide names with `game/`.
2. With the Rust script open, choose **Insert… → Gameplay variables**. Inside the generated `update` function, call the inserted helpers.

```rust
if gameplay::integer("score").is_some_and(|score| score >= 2) {
    gameplay::set_toggle("course_complete", true);
    gameplay::set_text("course_tip", "Course complete");
}
```

In this example, declare `score` as Integer, `course_complete` as Toggle, and `course_tip` as Text. Bind a HUD label to `course_tip` to show the change during Play. Use `gameplay::set_integer` to write an Integer, or `gameplay::number` and `gameplay::set_number` for a Number variable. Read Text with `gameplay::text("course_tip", &mut buffer)`, where a 64-byte buffer fits the maximum length.

Reads return `None` if a variable is absent or has a different type, or if the Text buffer is too small. You can read your own writes during an update. Writes become visible to other scripts after the callback succeeds. An invalid write faults the update and discards its pending gameplay changes and movement.

## Write gameplay in Rust

For project-specific gameplay, start with the [Showcase game crate](../projects/showcase/game/src/lib.rs). It implements a Patrol component, declares fields for the Inspector, and installs a system through the scene runtime. Give your component a stable string ID and declare its fields through `GameComponent`. Register the component in the host before loading the project. The [editor](../apps/zeph-editor/src/main.rs) and [player](../apps/zeph-player/src/main.rs) call the same registration function, so both understand the scene data. The [registration API](../crates/zeph-render/src/components.rs) and [scheduler](../crates/zeph-schedule/src/lib.rs) are the reference for extending this path.

Use `GameComponent::field_description` to supply help text for registered fields. The Inspector and `zeph-edit inspect-properties` use that text. A linked native component owns its live ECS data and can expose a diagnostic snapshot with `runtime_fields`.

For a Rust/Wasm project script, declare a field with `//@property` and put a `///` comment above it. This supplies its Inspector control, completion, hover help and runtime access through `props::get("field_name")`. Luau uses `--@property` and `---` for the same workflow, with direct access through `script.field_name`. [Script property examples](script-api.md#looking-up-a-property-while-typing)

Rust games are linked into their editor or player build. The reload demo below uses a separate versioned interface for a trusted native module.

## Reload Rust gameplay during development

Try Rust hot reload by building the sample module and opening its Showcase scene in a debug player. These paths are for Windows.

```sh
cargo build --locked -p zeph-gameplay-module
cargo run --locked -p zeph-player --features gameplay-reload -- --scene gameplay-reload --gameplay-module target/debug/zeph_gameplay_module.dll
```

In another terminal, rebuild the module with `cargo build --locked -p zeph-gameplay-module --features fast` and press **F5** in the player. The actor keeps its position and changes speed. A rejected candidate leaves the running gameplay in place. Use locally built, trusted modules since they execute inside the player process. On Linux and macOS use `libzeph_gameplay_module.so` and `libzeph_gameplay_module.dylib`, respectively.

Add `--capture FILE.png --capture-tick N` to check a module with headless rendering. Build the player with `--release` for standalone export.

The current module option is scoped to the `gameplay-reload` demo in the debug standalone player. Use the [module source](../crates/zeph-gameplay-module/src/lib.rs) and [versioned interface](../crates/zeph-gameplay/src/abi.rs) to study what crosses the boundary. The runtime keeps the running module when a replacement fails interface, state restore, or command validation. The editor's Play session and general Rust components use the linked path.

## Use Luau gameplay

1. Open **Luau Script Workshop** or select an entity in your own project. Choose **Add Component → Luau Script**.
2. Pick an existing script or choose **Create Script…**, enter a name, and select **Create & Attach**. The generated script moves the entity along X. **Speed** in the Inspector sets how quickly it moves.
3. Use **Edit Script** to open it in Scripts. Choose **Save Source**, then press **F5** to run it. Stop and restart Play after saving source changes. Save the project to retain the attachment.

**Open Script** uses the app associated with `.luau`. The asset ID survives a file move through Assets.

The **Scripts** sidebar lists **Luau**, **Rust**, and **WGSL** files, with a language icon on each row. Files keep their place as you open and close them. Search by name, language, or path, and hover a row for its project-relative path. Use the sidebar button beside **New Script…** to hide or show the list. Use **Refresh script files** beside the filter after adding sources outside the editor. A colored indicator marks unsaved work. Right-click an open script row and choose **Close Script** to close that buffer. WGSL rows open the project shader editor and its surface API reference. [Project surface shaders](project-shaders.md)

Use **Scripts → New Script…** to create a file before choosing an entity. Drag a Luau file or a built Rust script from the sidebar or Assets onto a Hierarchy entity. This adds the matching script component and assigns the source in one undoable edit. You can also drop onto a compatible **Script** field in Inspector. To start with a component already in place, choose **Luau Scripted Entity** or **Rust Scripted Entity** from the Hierarchy creation catalog.

Use **New Module…** from an open Rust script to create a reusable file such as `movement.rs` with helper functions or structs. The editor adds its `mod` declaration to `lib.rs`. Luau files created with **New Script…** can stay unattached. Reuse across Luau files would require project-local imports in the runtime and exporter.

Click or drag the minimap on the right to scroll through a script. The highlighted region shows what's visible in the editor.

Choose **Outline** beside **Files**, or press **Ctrl+Alt+F** from the source editor, to find functions in the current Luau or Rust file. Click a result or use the arrow keys and **Enter** to jump. **Returned function** is the anonymous function in a Luau `return function(...)` expression. The outline follows unsaved edits and works with language tools turned off.

The generated starter includes types for `actor.id`, `actor.x`, `actor.y`, and `actor.z`. Actor inputs are read-only snapshots. Return `{{actor.id, x, y, z}}` to request a move.

The Scripts tab shows line numbers, syntax colors, and syntax errors in Luau builds. With the source focused, press **Ctrl+G** to go to a line. If your editor includes the bundled language server, opening a script starts Luau Tools. For a source build, put `luau-lsp` on PATH or set `ZEPH_LUAU_LSP` to its absolute path and click **Enable Luau Tools**. Suggestions appear after a brief pause while typing. **Tab** accepts a faint inline suggestion. For the completion list, press **Ctrl+Space**, then accept with **Enter** or **Tab**. **Escape** dismisses suggestions. Hover a diagnostic underline or click an entry in **Problems** to jump to the reported position. In VS Code, set `luau-lsp.platform.type` to `standard`. [Luau Language Server](https://github.com/JohnnyMorganz/luau-lsp)

With Luau Tools on, hover over a name to see its type and available documentation. **Ctrl+click** the name or press **F12** at the caret to go to its definition in project script source.

With Luau Tools or Rust Tools running, place the caret on a symbol and press **F2**, or choose **Rename Symbol** in the source menu. Enter the new name and select **Preview** to review the changed lines in each source file. **Apply Rename** updates the open editors as one operation. **Save All** writes the files. Use **Undo Rename** or **Redo Rename** in a changed file's context menu to reverse or repeat the operation across its files.

Rename uses the references identified by the language tools. Project Rust supports references across managed modules within the crate. Review the preview for dynamic names and check for collisions with existing identifiers, especially in Luau. If a source file changes while the preview is open, start a new preview before applying.

While editing, syntax and language-server diagnostics update after a 500 ms typing pause by default. Open **Problems** at the bottom of Scripts for messages and source locations. Change the delay in **Editor Preferences → Scripts**. Manual completion remains available while diagnostics are pending.

Both Luau and Rust color matching brackets by nesting depth. Toggle **Rainbow brackets** in **Editor Preferences → Scripts**.

With Luau Tools enabled in a Luau build, `ZephEntityUpdate` types all three arguments and offers `id`, `x`, `y`, and `z` on `actors[1]`. Return `{{actor.id, x, y, z}}` to set local translation or `{}` to leave it alone.

```luau
local update: ZephEntityUpdate = function(tick, actors, speed)
    local actor = actors[1]
    return {{actor.id, actor.x + math.cos(tick / 30) * speed / 60, actor.y, actor.z}}
end
return update
```

The generated starter uses inline types for use in external editors.

An entity script returns `function(tick, actors, speed)`. The Luau Script component supplies that entity's **Speed** value, which defaults to 1 unit/s. The single read-only actor row holds ID 1 and the entity's local XYZ position. Return `{}` to hold position or one move row `{{1, x, y, z}}`. The function runs at 60 Hz. A fixed-update error stops that instance at its last accepted pose and logs the error in the Console. Click the entity ID in the log to select it in the Hierarchy and Inspector.

### Expose properties in the Inspector

Choose **Insert… → Inspector property** in Scripts, or use **Alt+Enter**. Enter a stable lowercase name, pick the control and set its default. Available controls are Number, Toggle, Integer, Integer Slider, Number Slider, String, Vector3, and Entity. Sliders require a minimum and maximum. Vector3 has separate X, Y and Z fields. The Inspector stores an override per entity and **Reset** restores the script default.

Write declarations by hand with one `--@property` per line in the Luau comment header. Use `type` to choose a control. Number and Toggle can be inferred from their defaults. On a new script, **Insert…** also offers entity and scene fixed-update hooks.

```luau
--!strict
--@property {"name":"travel_rate","label":"Travel rate","default":1,"min":0,"max":20}
--@property {"name":"reverse","label":"Reverse movement","default":false}

type Settings = { travel_rate: number, reverse: boolean }

local update: ZephConfiguredUpdate<Settings> = function(tick, actors, speed, settings)
    local actor = actors[1]
    local direction = if settings.reverse then -1 else 1
    local x = actor.x + direction * settings.travel_rate * speed / 60
    return {{actor.id, x, actor.y, actor.z}}
end
return update
```

Declared properties arrive as a read-only table in the fourth callback argument. A Vector3 is a read-only table with `x`, `y`, and `z` fields. Changing a default updates entities that use the default. If a declaration changes type or its bounds exclude a saved override, Play uses the new default until you update or reset that override. The **Luau Script Workshop** demonstrates these controls on two instances of the same script.

### Pick an entity for a script

1. Choose **Insert… → Inspector property → Entity**, then save the Luau script or build the Rust module. An Entity property starts unset.
2. Select the entity that owns the script. In its Inspector, open the new property and search for the target by name or ID. You can also drag a Hierarchy row onto the field.
3. Read the stable scene ID from the property. Luau receives an optional string in its fourth argument. In Rust, generate **Read property** and pass it a 64-byte buffer to get `Option<&str>`. See the [Luau and Rust examples](script-api.md#entity-property).

Renaming the target keeps its assignments. Duplication remaps links when both sides are duplicated together. Clear incoming links before deleting their target. If you change scripts or remove a declaration, use **Unused entity references → Clear** in the original component to remove its saved assignment.

### Pick an asset for a script

1. Choose **Insert… → Inspector property → Asset** and pick a kind. Save the Luau script or build the Rust module.
2. Select the entity that owns the script. Use the property picker in the Inspector, or drag a compatible item from Assets onto the field. The property starts unset.
3. Read the namespaced ID in Luau or generate **Read property** in Rust. The ID stays the same when you move the asset through the Assets panel. Export includes the asset and its cooked dependencies. [Script API examples](script-api.md#asset-property)

The picker supports meshes, textures, animations, HDR environments, fonts, and audio. If the asset goes missing, choose a replacement, Unset, or Reset. If you remove the declaration or change its kind, **Unused asset references → Clear** removes the saved assignment.

### Engine checks for Luau

The **Scripted Orbital Formation** sample uses a scene-wide `script` ID resolving to a UTF-8 `.luau` asset. Its callback receives the fixed tick and read-only actor rows in `{id, x, y, z}` order and returns a dense array of moves in the same format. The host checks actor permissions, duplicate moves and position bounds before applying a batch.

```sh
cargo run --locked -p zeph-player --features luau -- --scene scripted-motion
cargo run --release --locked -p zeph-player --features luau-jit -- --scene scripted-motion --capture target/luau.png --capture-tick 120
cargo bench --locked -p zeph-luau --bench batch
```

## Use WebAssembly plugins

```sh
cargo run --locked -p zeph-player --features wasm -- --check-project
cargo run --locked -p zeph-editor --features wasm -- projects/showcase
cargo bench --locked -p zeph-wasm --bench startup
```

The `plugin` ID resolves to a core WebAssembly binary under `assets/plugin/`. The showcase's editable source is `projects/showcase/source/shuttle.wat`. Standalone export includes the `.wasm` file and uses the player build you provide.

A plugin exports `abi_version() -> i32` returning `1` and `update(tick: i64)` for the fixed timestep. The `zeph_v1` imports `actor_count()` and `actor_at(index)` enumerate the current actor handles. The host grants `position(handle, axis)` and `move_actor(handle, x, y, z)` separately. Each update runs with a fuel budget, and each instance has its own memory and state. A trap discards the entire move batch and faults that instance.
