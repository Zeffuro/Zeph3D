# Editor automation

An AI assistant or local integration can inspect and edit a project in the visible Zeph3D editor. The same typed edits also work in windowless sessions and batch jobs.

[Documentation](README.md) · [Zeph3D](../README.md)

## Type commands in the editor

Open **Console** and enter `help` in the command field. Try `scenes workshop`, `scene entity-workshop`, `entities beacon`, `select beacon`, and `frame`. The entity list links to the matching objects. Enter runs the command, and Up and Down recall commands during the current session.

Type part of a command or entity name for suggestions. **Tab** fills the first suggestion, and clicking a suggestion fills that choice. **Escape** dismisses the list. Use `clear` or `cls` to clear messages.

Move the selection with `move 1 0 0`, rotate it with `rotate y 45`, or scale it with `scale 1.5` or `scale 1 2 1`. These commands use the viewport's active space, pivot, and snap settings. Add `@entity-id` before the numbers or axis to edit a different object while keeping your selection. For example, `move @beacon 1 0 0` moves `beacon` using its own transform and pivot. Use `set translation.x 4` for a local coordinate, `set name Ridge Beacon` for a name, or `set zeph/visual-offset.x 2` for a component field. Component and visual values accept JSON, including `null` to reset a component field or clear the visual.

Use `actions <filter>` to find editor and enabled extension action IDs. Type an ID to open its usual controls or run an action that takes no arguments. Use `edit <action-id> {arguments}` to submit explicit authoring arguments through the same schema used in Find Action. For example, `edit set_scene_title {"scene":"main","title":"Arrival"}` changes the title of the scene with ID `main`. For Play, use `play`, `pause`, `step` or `stop`. Authoring actions use the editor's normal validation and Undo.

## Control a visible editor

Have the client launch `zeph-editor --control-live PROJECT` with stdin and stdout connected to the client. Pass a project directory or manifest as `PROJECT`. The window stays available for ordinary editing while the client reads state, opens panels, selects objects, edits, and runs Play. To enable the connection for a project you already opened through the shortcut, reopen it through the client. The connection uses the launched process's local pipes.

Send one JSON object per line and read one response per request. Each request carries a protocol version and an ID. The response echoes the ID and contains a `result` or `error`. For example, when launching the Showcase:

```jsonl
{"version":1,"id":1,"command":{"kind":"inspect"}}
{"version":1,"id":2,"command":{"kind":"actions"}}
{"version":1,"id":3,"command":{"kind":"select_scene","scene":"entity-workshop"}}
{"version":1,"id":4,"command":{"kind":"select_entity","entity":"beacon"}}
{"version":1,"id":5,"command":{"kind":"activate_panel","panel":"inspector"}}
```

Start with `inspect` to discover scene and entity IDs and `actions` to list actions and their availability. Send authored edits through `invoke` with the matching action ID and edit object. Changes go through editor validation and history, so you can inspect them in the viewport or Undo them. Use the editor's Save command when you want to write them to the project.

## Apply a batch with zeph-edit

Save the commands in a JSON file and run `zeph-edit apply PROJECT COMMANDS.json` for a preview. Append `--save` to update the opened project or `--output MANIFEST.json` to create a copy. The CLI validates the whole command list before saving.

```json
[
  {
    "command": "set_entity_transform",
    "scene": "entity-workshop",
    "entity": "beacon",
    "transform": { "translation": [0, 0.8, 0], "scale": [0.62, 0.62, 0.62] }
  }
]
```

## Inspect and edit entity properties

Run `zeph-edit inspect-properties PROJECT` to discover registered component IDs and the field types, defaults and ranges. Run `zeph-edit inspect-properties PROJECT SCENE ENTITY` for that entity's effective values, including defaults and linked prefab values. The response includes the revision and the schema version of each attached component. The matching editor requests work in both `--control-live` and `--control-stdio`.

If a script property changes type or bounds and its saved value no longer fits, inspection reports `stale: true` and `authored: true` on that field. Its `value` is the current script default. Look up the same key in the component's `stored_fields` to see the saved value. For inherited entity links, the ID identifies the target in that prefab instance. Restoring a compatible declaration makes the value active again. To clear it, set the field to `null`.

For a registered game component, the entity response includes `referenced_fields` with the names, types and read or write access available through entity references in Play. For example, Patrol lists writable `speed` and read-only `distance`. Authored values are under `fields`. Computed values such as Patrol's current distance are available during Play.

```jsonl
{"version":1,"id":1,"command":{"kind":"inspect_properties"}}
{"version":1,"id":2,"command":{"kind":"inspect_properties","target":{"scene":"main","entity":"beacon"}}}
```

Save a property patch like this and run `zeph-edit set-properties PROJECT PATCH.json` to validate it. Append `--save` to persist it with the editor's external-change checks or `--output COPY.json` to write a new manifest. A freshly opened CLI session starts at revision 0. In editor control, send the same object as `patch` in a `set_properties` request and use the revision from the entity inspection. A successful batch reports `changed` and the resulting revision and can be undone in one step in the editor.

```json
{
  "revision": 0,
  "edits": [
    {"scene":"main","entities":["beacon"],"component":"zeph/outline","fields":{"width":6,"red":0.8}},
    {"scene":"main","entities":["beacon"],"component":"zeph/transform","fields":{"translation":[1,2,3]}}
  ]
}
```

Each row applies its fields to all listed entities. Use one row per entity and component, even when changing several fields. A failed field validation or stale revision leaves every value in the batch unchanged. For a field with a default, pass `null` to restore it. Transform has three vector fields, `translation`, `rotation_degrees` and `scale`. Use `"present":true` to attach a component, optionally including some fields in that row. Use `"present":false` without `fields` to remove it. Each field's `runtime` flags describe access from scripts attached to the entity in Play.

Marker size is the scalar `showcase-tools/marker-size` field under `zeph/transform`. Entity inspection includes it for IDs matching `showcase-marker-[0-9]+` and reports `mixed: true` and a null value when the scale axes differ. Submit `"fields":{"showcase-tools/marker-size":0.5}` to set all three scale axes together, or use `null` to restore unit scale. Use either Marker size or `scale` in the same row. The edit uses the transform's local and composed world validation. Editor extension activation controls whether the Marker size widget appears. CLI and MCP expose the alias for matching authored entities independently of editor workspace preferences.

Linked properties report `inherited` or `override` under `origin`. A transform vector also reports `axis_origins`. To restore prefab inheritance, use `"revert":{"translation":["x"]}` in a `zeph/transform` edit, or `"revert":true` for a name, visual or entire component. A removed inherited component appears with `present` set to `false` and can be restored with the same component revert. A revert row accepts linked members and omits `fields` and `present`.

Use `zeph/entity` with `{"name":"New Name"}` in `fields` to rename an entity while retaining its ID. Use `zeph/visual` to change the authored Visual. Set `definition` to a complete visual object such as `{"type":"sprite","texture":"texture/card","size":[2,1]}` or pass `null` to clear it. To change only part of an existing visual, omit `definition` and set the individual fields.

- Sprite fields are `asset` for its `texture/` ID, `size` as `[width,height]`, and `facing` as `fixed`, `face_camera`, or `face_camera_upright`. A `null` facing resets it to `fixed`.
- Mesh fields are `asset` for its `mesh/` ID and `material` for an authored material ID. A `null` material restores the mesh's embedded materials.

An individual field edit retains all other visual settings on each targeted entity. The targets must all have a visual that supports the fields in the request.

An attached script's declared properties appear with full authoring keys such as `script_property/script/probe/rate`. Copy that key into `fields`. Numbers and toggles use JSON numbers and booleans. Inspector integer, string, vector, entity and asset overrides use a tagged value such as `{"type":"integer","value":2}`. Use `null` to restore the declared default. The field's `runtime.component` and `runtime.field` give the address used by its attached script, such as `zeph/script-properties` and `rate`. The inspection also includes stored data whose schema is unavailable.

Animation State Machine, Gameplay State Machine, Sprite Animation, Surface Shader and Box Trigger 3D expose a structured `definition` field. Read its typed value from an existing attachment to see its structure. A state machine using a shared graph includes `graph` in the definition. The field schema reports what `null` does. It restores the default Gameplay State Machine or Box Trigger 3D settings and removes an Animation State Machine, Sprite Animation or Surface Shader attachment that needs a definition.

## Connect an MCP client

Configure the client to launch `zeph-edit mcp PROJECT` over stdio. The server opens an authoring session for a project directory or manifest. Its tools discover scenes and entities, list property schemas, read effective values and script access, apply property batches, and run other typed edits. Use the revision returned by inspection when submitting changes.

The server also lists two read-only resources, `zeph://reference/editor-control` and `zeph://reference/script-api`. Clients can read the command examples and script reference shipped with the running executable. For a stdio client configured with `command` and `args`, use the absolute path to `zeph-edit` as the command and `["mcp", "/absolute/path/to/project.json"]` as the arguments.

Use `save_project` to save to the opened project. The server checks whether the manifest or its split scene files changed on disk. Use `save_copy` with a new `.json` or `.zephproject` filename in the project directory to keep the current edits in a separate manifest. A copy of a split project gets independent scene files. The session remains on the original project after saving the copy.

On script components, `attachment_enabled` reports whether a script is assigned and enabled. A field's `runtime.read` and `runtime.write` describe what a running attachment in a player with that scripting language can do. You can inspect and edit the authored defaults while an attachment is disabled.

To edit a visible window, connect to the editor's live control session described above.

## Windowless control and command reference

Launch `zeph-editor --control-stdio PROJECT` for a windowless session using the same protocol. The examples below show the contents of the request's `command` field.

Use `{"kind":"set_motion_vectors","enabled":true}` to toggle the motion diagnostic. `inspect` reports `viewport.motion_vectors_requested` and the live `viewport.motion_vectors` sample when available. Indexed HDR scenes report `indexed_candidates` and `indexed_template_indices` in the sample.

Use `{"kind":"set_anti_aliasing","mode":"taa"}` to select Temporal AA. The live `viewport.temporal_aa_samples` reports the accumulated sequence length when supported. Select `off`, `fxaa`, or `msaa4x` to resume the usual viewport mode.

Set **Viewport resolution** in **Editor Preferences** to Adaptive to reduce render size in smaller docks. The same workspace setting is available through `{"kind":"set_viewport_resolution","mode":"adaptive"}` or `"mode":"fixed"`. In `inspect`, `viewport.width` and `viewport.height` are the coordinate bounds for input. `viewport.render_width` and `viewport.render_height` report the texture size once the live viewport exists.

Use `{"kind":"set_ascii_view","enabled":true,"source":"depth"}` to show depth glyphs. Omit `source` to use color. `inspect` reports `viewport.ascii_view` and `viewport.ascii_source`.

Use `{"kind":"preview_demo_conversion","scene":"hierarchy","tick":30}` to review a proposed conversion. Apply it through `invoke` with action `convert_demo_geometry` and edit `{"command":"convert_demo_geometry","scene":"hierarchy","tick":30}`. The same edit works in a `zeph-edit apply` command array.

Use `inspect_recipe_packages` for installed versions and `preview_recipe_package` with a `package` object to validate one manifest. `preview_recipe_package_file` accepts a `path` relative to the project. Invoke `install_recipe_package` with the typed `{"command":"install_recipe_package","package":…}` edit to install or upgrade one package. For a coordinated upgrade, `preview_recipe_package_files` and `install_recipe_package_files` take a `paths` array. Use `preview_recipe_packages` with a `packages` array or invoke `install_recipe_packages` with the matching edit to submit manifests directly. `zeph-edit apply` accepts both edit forms and can open a project directory or a saved manifest.

On HDR scenes, invoke `set_ambient_occlusion` with a `scene` and an `ambient_occlusion` object containing `enabled`, `radius`, `intensity` and optional `multi_bounce`. Multi-bounce defaults to `false` and brightens diffuse ambient contact shading based on the surface color. Use null to remove the settings. Send `set_lighting_preview` with `view` set to `ambient_occlusion` or `linear_depth` and an `enabled` flag to toggle diagnostics.

Invoke `set_height_fog` with a `scene` and `height_fog` settings containing `enabled`, `color`, `density`, `base_height` and `half_height`, or null to remove them. Use `set_fog_preview` to toggle the fog-factor diagnostic.

Invoke `set_shadow_cascades` with a `scene` and `shadow_cascades` settings containing `enabled`, `split_depth`, `blend_width` and `far_depth`, or null to restore the single shadow map. The optional `filter` accepts `box` (nine equal weights), `tent` (nine interpolated weights) or `bilinear` (four comparisons). An omitted filter preserves `box`. New cascades added in the editor use `tent`. Pass `shadow_cascades` or `shadow` to `set_lighting_preview` for the diagnostic views.

Each cascade uses a 1024 × 1024 tile by default. Set `ZEPH_CASCADE_SIZE=2048` before starting the process to use 2048 × 2048 tiles. This requires a 4096 × 2048 depth atlas and increases its storage from 8 to 32 MiB. On devices that cannot allocate it, restart without the override. Single shadow maps stay at 1024 × 1024.

Use `inspect_materials` to list authored materials. The `set_entity_property` action accepts a Visual edit with `value:{"type":"mesh","asset":"mesh/material-swatch","material":"swatch-both"}`. Omit `material` to use the materials stored in the cooked mesh.

```jsonl
{"version":1,"id":1,"command":{"kind":"select_scene","scene":"entity-workshop"}}
{"version":1,"id":2,"command":{"kind":"select_entity","entity":"beacon"}}
{"version":1,"id":3,"command":{"kind":"inspect"}}
{"version":1,"id":4,"command":{"kind":"actions"}}
```

Use `invoke` with an action ID and optional typed `edit` arguments, or use `begin_edit`, `preview_edit` with an `edits` array, `commit_edit`, and `cancel_edit` for a gesture. Use `pick` with a `cursor` in render pixels. A live pick requires a current viewport frame. Layout controls include `set_panel`, `focus_viewport`, `reset_layout`, and `save_layout`.

Use `set_transform_settings` followed by `transform_selection` to apply the same pivot, axis and snap rules as the viewport. The `navigate` command accepts camera operations such as `{"operation":"frame_selection"}` and `{"operation":"axis_view","view":"top"}`. The current alignment appears in `viewport.camera.axis_view` in `inspect`. Use `save_as` and `open_document` for document changes. An open request with unsaved edits requires an explicit `unsaved` choice of `"save"` or `"discard"`.

Use `{"kind":"set_construction_grid","enabled":true}` to toggle the grid for the workspace. `inspect` reports its setting in `viewport.construction_grid` and the current plane in `viewport.grid_plane`.

Use the `set_entity_property` action to assign one property to an explicit list of entities. For example, a local X edit uses `"property":{"field":"transform","property":"translation","axis":"x","value":1.25}` in the edit command.

Use `inspect_components` to read registered types, schema versions, field ranges, and defaults. Set a component field with `"property":{"field":"component","component":"zeph/visual-offset","property":"x","value":1.75}`. Use `null` to reset the field, or `"property":{"field":"component_presence","component":"zeph/visual-offset","present":true}` to attach the component. Unavailable component data survives Save As. Required unavailable types prevent Play and export until the type is supported or the component is removed.

Use `"property":{"field":"component_fields","component":"zeph/visual-offset","fields":{"x":null,"y":1.25}}` to edit several fields as one action. Omitted fields keep their values. The editor and `zeph-edit apply` validate every selected entity before committing.

Shared Visual v2 uses `source_entity` for a scene entity ID and `mesh_asset` for a cooked `mesh/` asset ID. The property action also accepts the v1 names `entity` and `mesh`. Pass `null` to clear either reference.

Use `preview_component_migration` to get an upgrade summary and a preview token. Pass its `revision` and `preview` values with an `output` path to `write_component_migration` to create the new manifest. Use `cancel_component_migration` to close the editor dialog.

Use `select_scene`, `close_scene_tab`, and `move_scene_tab` to manage scene tabs. The move takes a scene ID in `scene` and a zero-based destination `index`. The `inspect` response includes their order. Use `inspect_prefabs` with an optional `prefab` ID to read its source, or omit the ID to list definitions and active scene instances. The result includes resolved member IDs. Use `select_prefab` to choose a definition in the dock. The action catalog includes scene creation, prefab capture, definition edits, instantiation, revert, apply, and detach.

Use `inspect_recipes` with an optional `recipe` ID to read recipe parameters and dependencies. Send `preview_recipe` with a `request` containing `recipe`, `scene`, `instance`, and optional `parent`, `transform`, `mode`, and `parameters`. The mode is `linked` or `detached`. For `preview_recipe_refresh`, supply `scene`, `instance`, and an optional replacement `parameters` map. Use `inspect_recipe_preview`, `apply_recipe_preview`, or `cancel_recipe_preview` to manage the staged result. The action catalog also exposes `define_recipe`, `apply_recipe`, and `refresh_recipe`.

Send `{"kind":"play","command":{"operation":"start"}}` to start play. The same command accepts `pause`, `resume`, `step`, `advance` with `ticks`, and `stop`. The windowless session advances through explicit steps while paused. Use `inspect_play_frame` to sample projected geometry and read `indexed_instance_pose_hash` for indexed scenes. Use `game_view` for runtime camera changes.

Play state includes `script_fault_count` and the first 32 `script_faults` for the current scene session. Each entry gives the scene, entity, language, source asset when known, message and first observed tick. After a fault, send `{"kind":"play","command":{"operation":"restart_scripts"}}` to reset that scene to tick zero using saved Luau and built Rust scripts. A successful restart discards runtime changes and preserves pause. Resolve unsaved script edits, recording and pending position changes first.

For a paused Rust fault, **Script errors → Rebuild & Restart** builds saved source and restarts only after the new module and scene load successfully. Editor state includes `rust_build` with `asset`, `message` and `status` (`building`, `failed` or `succeeded`). It is null without a build or WebAssembly support.

Send `{"kind":"inspect_play_frame","skin_pose_for":"actor-visual"}` to read the authored skinned entity's fixed Play pose. The `skin_pose` result contains its world `model` matrix and model-space skinning `palette` in cooked joint order. Each matrix is a flat, column-major array. The result is `null` when the entity has no live skin.

Use `{"kind":"inspect_play_audio"}` to read the live audio state, applied emitter position, and device frame count. While `pending` is true, the last applied sample may precede the requested transport change. Send `{"kind":"set_play_audio_muted","muted":true}` to mute Play audio. Windowless editor control opens no audio device.

While paused, send `{"kind":"inspect_play_positions"}` to review changed local positions by entity ID. Pass the returned `sample` and the desired entity IDs in `{"kind":"apply_play_positions","sample":"SAMPLE","entities":["actor"]}`. A stale sample requires a fresh inspection. Successful apply returns to Edit.

Use `activate_panel` with `panel:"input"` to show the input dock. `inspect_game_input` returns the project map, pending actions and the previous fixed tick. Send `game_input` with an `event` such as `{"type":"button","device":{"kind":"keyboard","id":200},"control":{"keyboard":"d"},"pressed":true}`. Use `set_input_map` through the action registry to change the project map. The `apply_input_preset` command accepts `all_devices`, `keyboard`, `gamepad` or `touch` in its `preset` field. The standalone player accepts `--scene input-workshop --input-replay TRACE.json` with a `ticks` count and an ordered `events` array of `{tick,event}` entries. Add `--capture FILE.png` to render the resulting pose.

Add `--record-action-replay ACTIONS.json` when running a physical input trace to save its resolved action frames. Play the recording with `--input-replay ACTIONS.json` in the same scene. The recording uses the original action values after bindings change and retains ordered navigation commands.

To record directly in the editor, select an action-input scene and open **Project → Input Map → Record Play**. Stop Play, enter a new filename in the Input dock, then select **Save replay**. The player opens it with the same `--input-replay` option. Direct control uses `play` with `operation:"start_recording"`, followed by `save_play_recording` after Stop.

A recording covers one run of one scene. **Pause → Restart** resets the scene during ordinary Play. During Record Play, the menu click is captured and the scene stays paused. To record a fresh run, stop Play, save the take you want to keep, then choose **Record Play** again.

To record a standalone run, launch an action-input scene with `--scene character-course --record-action-replay ACTIONS.json` and close its window normally to save. Launch the same scene with `--input-replay ACTIONS.json` to replay it.

Menu-only scenes also support `--input-replay`. Send the same input you would use in Play to open and operate the menu. The player prints the final menu snapshot with the `Runtime UI` prefix. Add `--capture` to save a PNG of the resulting screen.

For `character-course`, `inspect_play_frame` includes the actor, ground, camera, and checkpoint state. The same replay format drives the standalone player, which prints a `Character` snapshot. Invoke `set_character` with a scene ID and the desired `character` settings from `inspect` to edit the authored configuration.

For Foot Placement, contact `clearance` is the minimum signed distance of the sampled boot geometry from the probed ground plane, in world units. Negative values indicate penetration. A separate `left_edge` or `right_edge` can report a raised surface and the additional upward target shift. Edge clearance is `null` if the solved boot moved clear of the surface's footprint.

Define collision layers in **Project Settings → Collision Layers**. Under **Character**, assign memberships to boxes and terrain in **World colliders**. The **Motor → Collision mask** selects surfaces the capsule can stand on or hit. **Camera rig → Obstruction mask** selects surfaces that can push the camera closer. The Showcase course assigns the wall behind the spawn to the camera alone. A custom selection with every checkbox clear matches no layers.

For ability trials, `inspect_play_frame` and the standalone `Character` snapshot include target health, cooldown, result, and restart count. Set the trial's `delivery` to `{"kind":"projectile","speed":9.0}` through `set_character` to make a Ray ability travel. The snapshot reports active positions under `projectiles` and the latest termination tick under `last_impact_tick`. Use `set_input_map` to edit the `ability` and `reset` actions.

For `navigation-course`, invoke `set_navigation` with the scene ID and the desired `navigation` settings from `inspect`. During Play, send `navigation_order` with a `command` such as `{"type":"select_all"}` or `{"type":"move","destination":{"x":12,"z":7},"queued":false}`. The command also accepts `select` by authored IDs, `cancel`, and `set_unit_enabled`. Use `navigation_pointer` with a render-pixel `position` and an `intent` of `{"type":"select","additive":false}` or `{"type":"move","queued":false}`. The `navigation` snapshot in `inspect_play_frame` lists units, routes, selection, and rejected moves. For standalone replay, include the board's authored `seed` and wrap each typed order as `{"tick":0,"event":{"navigation":{"type":"select_all"}}}`. The player prints the final `Navigation` snapshot.

**Crowd Navigation Passing Bay** demonstrates exclusive cells and passing on flat or baked RTS boards. In Play, send the west unit toward the east unit's cell `(7, 1)`, then send the east unit toward `(1, 1)`. The first unit backs into the bay so the opposing unit can pass. Toggle the feature under **Inspector → Navigation board → Crowd avoidance** or set `crowd_avoidance` through `set_navigation`. The Play snapshot reports whether units are waiting and which cells they reserved.

For `lane-battle`, use the same commands to author the nested `navigation.lane` settings and move the hero. Send `game_input` for the bound ability and restart actions. Replay files can mix those input events with typed navigation orders. The `navigation.lane` snapshot includes hero health, energy, cooldown, objective health, wave count, result, and each unit's gameplay visibility. Combat controls wave-unit selection eligibility and lifetimes.

**Lane Battle with Crowd Avoidance** enables the same **Crowd avoidance** setting for lane waves. A claimed spawn cell defers its unit until a later wave. Move the hero into an incoming spawn lane to see a unit wait, then clear the cell. The Play snapshot reports deferred spawns with the lane state.

For `duel-lab`, `set_duel` applies the scene's authored `duel` settings from `inspect`. Send `game_input` using keyboard device IDs 0 and 1 for the two seats. `inspect_play_frame` returns the combat snapshot, a BLAKE3 hash, and current collision boxes under `duel`. Pause Play before passing a matching snapshot to `restore_duel`. The standalone `--input-replay` path prints the same `Duel` report after the last tick.

Use `inspect_runtime_ui` to read the scene's UI document, active layer, focus, bounds, and scale settings. Send `runtime_ui` with a `command` such as `{"operation":"navigate","direction":"down"}`. The control also accepts `pause`, `back`, `activate`, `set_scale` with a `value`, and `pointer` with `id`, `phase`, and render-pixel `position`. Send `game_input` to drive the same menu through the project's action map. Runtime UI documents are versioned JSON assets under `assets/ui` and travel with a standalone export.

For an Item list, `inspect_runtime_ui` includes `item_list` with the total record count, first row position, active and selected IDs, and visible record bounds. It also reports `show_icons` on the list and the optional `icon` ID for each visible record. Its `scrollbar` gives the track, thumb, and clipping rectangle when needed. Scroll with pointer input on the track or thumb, or use `{"operation":"scroll","position":[240,160],"rows":3}`. Runtime game values appear in `inspect_play_frame`. Item list values use `{"items":[{"id":"relay-key","label":"Relay key","icon":"texture/relay-key"}]}`.

Use `inspect_ui_authoring` to read the effective UI document, editor selection, clipped bounds, and directional focus links. Use `select_ui_widget` with a `selection` containing the `document` asset ID and `widget` ID, or use `pick_ui_widget` with a render-pixel `position`. Set the preview through `set_ui_preview` with `settings` containing `width`, `height`, `insets` in left/top/right/bottom order, and `layer`. Enable overlays through `set_ui_focus_guides`, or invoke `test_runtime_ui` to run a menu test at the chosen dimensions. Invoke the `edit_runtime_ui` action with a typed edit. For example, `{"command":"edit_runtime_ui","document":"ui/workshop","operation":{"operation":"set_text","widget":24,"text":"KEEP SCALE"}}`.

For Grid layouts, `set_layout` accepts `min_cell_width`, `column_gap`, and `row_gap` in logical pixels. Omit `min_cell_width` to use the fixed `columns` count. An omitted axis gap uses `gap`. Read the existing layout first to preserve its other settings when submitting the edit.

Use `scroll_ui_preview` with `position` in preview pixels and signed `rows` to scroll a panel in UI Design. Positive rows scroll down. `inspect_ui_authoring` exposes the resulting panel offsets and clipping under `preview.scroll_panels`. Design scroll positions leave the authored layout and Test UI startup state unchanged.

For a selected widget, `inspect_ui_authoring` includes its `script_widget_name`. Set this through the `set_script_widget` action with `{"command":"set_script_widget","scene":"main","widget":24,"name":"inventory-panel"}`. Pass `null` as the name to clear the reference before deleting the widget.

Button host actions accept names such as `widget/toggle-visibility/inventory-panel` and `ui-signal/confirm-deploy`. A shared document must have the target Script name in each attached scene that uses the widget operation.

A button `intent` can also contain an ordered list of one to eight widget operations, gameplay variable actions, or signals. For example, `{"action_list":{"actions":["widget/show/inventory-panel","ui-signal/inventory-opened"]}}`.

The preview includes its effective layout `scale`. The `set_reference_resolution` edit takes a `resolution` array such as `[1920, 1080]` to enable fit scaling. Pass `null` to use window DPI scaling.

Use `copy_widget_branch` with `document` and a root `widget` ID to capture a group. Pass the returned object as `branch` in a `paste_widget_branch` edit with a destination `page` and optional `parent` widget ID. Use `duplicate_widget_branch` with `widget` to copy the group in its current container.

Use `define_component` with `name` and source root `widget`, and `insert_component` with `name`, destination `page`, and optional `parent`. Edits to the source propagate in the same undo step. Use `reset_component_widget` to clear the selected widget's local overrides, `make_component_independent` to keep the expanded branch as regular widgets, or `remove_component_source` to unregister a source without linked instances. The last three edits take `widget`.
The Assets dock refreshes automatically after filesystem changes under `source/` and `assets/`. **Refresh** starts a scan on demand. Use `inspect_assets` with optional `offset` and `limit` to query the index, job status, watcher state, and `scan_generation`. Use `filter_assets` with `query` and optional `asset_kind`, `select_asset` with a project-relative `path`, and `refresh_assets` to rescan. Send `import_asset` with `request` containing `kind`, `source`, `id`, and optional absolute `cooker` path. Use `cancel_asset_job` to cancel the active worker job.

For the bundled HUD atlas, `inspect_assets` reports the build input with `state` set to `bundled` and `path` set to `null`.

Send `move_asset` with a `request` containing the asset `id` and a project-relative `destination`. Use forward slashes. Wait for the `moved` outcome and a null `job` in `inspect_assets` before using the refreshed index. If `move_warning` is present, the location change succeeded and the old path needs attention.

Use `inspect_extensions` to get activation status and contribution IDs, and `set_extension_enabled` with an `owner` and `enabled` to change them. Registered actions run through `invoke`. Send `set_extension_property` with a `contribution` and a numeric `value` to edit one selected matching entity. Send `import_extension_asset` with a `contribution` and the same `request` shape as `import_asset`. `inspect_preferences` and `reset_preferences` operate on the workspace settings. Use `activate_panel` with `preferences` or `extension_tools` to open the corresponding dock.

Send `install_extension_package` with a local manifest `path`. Relative paths resolve from the project directory. A manifest declares an owner, version, engine range, exact dependency versions, capabilities, editor dock and command, and optional actor Wasm bytes. Use `activate_panel` with `{"plugin":"survey-tools/survey"}` for the sample's named dock.

Use `activate_panel` with `panel:"profiler"` in the visible editor. `inspect_profiler` returns timings, submission counters, resources and recent messages. Pass `limit` to bound the returned rows. `set_profiler_capture` and `set_collider_view` take `enabled`. `clear_profiler_samples` resets the sample history. GPU timing values are null until a supported query completes.

Select a point in **Overview** or a row in **Samples** to pin its frame. You can also pin the latest frame or the highest measured CPU or GPU time in the current history. **Render Graph** follows that selection while capture continues. **Follow latest** releases it. Clearing samples also removes the pin. `inspect_profiler` includes the separate `pinned_sample` even after it leaves the rolling history. Pass its ID to `inspect_render_graph` to inspect it. Omitting the ID still returns the latest frame.

Invoke `set_physics_hinges` with `scene` and `joints` to replace the list shown under `inspect.scene.geometry.joints`. Each hinge uses two zero-based `bodies` indices and two `local_anchors` as XYZ triples. Set Z to zero in 2D. In 3D, optional `local_axes` are normalized and default to +Z on both bodies. The same edit works in a `zeph-edit apply` command array.

`set_physics_collider` takes `scene`, a zero-based `body` index, and a `collider` object. Capsules and cylinders use `type`, `half_height`, and `radius`. A 2D box edit takes XYZ `half_extents` with zero Z. Its saved scene definition uses XY extents. The command also works with `zeph-edit apply`.

`set_physics_constraints` replaces `inspect.scene.geometry.constraints` for the supplied `scene`. Each joint takes two zero-based `bodies` indices, two XYZ `local_anchors`, optional `local_euler_degrees`, and a `motion` object with `type` set to `fixed` or `slider`. A slider accepts optional `limits` along the first frame's local X axis. In 2D use XY anchors and Z rotation. The same edit works with `zeph-edit apply`.

For GPU-culled draws, **GPU frustum survivors** shows how many candidates passed the camera frustum test. `inspect_profiler` returns the count in each frame's `submission.gpu_visible_instances`. The field is `null` when the count is pending, skipped, or unavailable, and `0` when the GPU culled every candidate.

**Render Graph → Latest submission** shows the scene's batching decision and why indexed geometry uses CPU or GPU visibility. Indexed samples include geometry groups, draw ranges, index width, and bytes staged or copied on the GPU for mesh buffers. The same information is available in `submission.authored_batching` and `submission.indexed_visibility`.

When available, **Indexed HDR camera shade** reports opaque and masked camera shading, including the scene pass before ASCII resolve. It excludes blended draws, shadows, UI, and the motion-vector visualization. In `submission.indexed_visibility.hdr_camera_shade`, `submitted_ranges` counts ranges covered by at least one encoded draw call. `draw_calls` counts each encoded call once, including each multi-draw call. `empty_ranges` counts ranges skipped because the CPU knew they were empty. GPU indirect draws can still submit ranges with no visible instances. `pipeline_binds` and `material_binds` count only the binds for indexed mesh shading.

Expand **Render Graph** in Profiler to see the captured frame's planned reads, writes, transitions and transient resource lifetimes. `inspect_render_graph` returns the latest captured graph or the graph for a retained `sample` ID. The response uses array indices for resource references and returns `null` when the requested graph is unavailable.

**Upload frame vertices** shows streamed raster inputs. With LDR Temporal AA, **Upload temporal frame inputs** also shows temporal settings, motion vertices and active indexed camera or history data. **Upload HDR frame inputs** shows lighting uniforms, HDR geometry and the inputs for the selected reprojection path. The control response reports these writes as `upload` transitions.

For opaque indexed geometry, the graph shows fresh uploads and resident instance buffers. GPU visibility shows the camera and candidate count feeding the frustum cull, followed by the draw's reads of visible instance IDs and indirect counts.

Open **Indexed HDR Workshop** to inspect sun and local shadow caster buffers. **Crossing Glass Workshop** shows translucent instance reads in HDR shading or later in **HDR temporal composition** when Temporal AA is enabled.

With **FXAA** selected, the graph shows the unfiltered color attachment feeding the **FXAA** pass. LDR screen overlays follow filtering in a depth-tested pass. HDR overlays draw at the end of the filter pass, after tone mapping.

For **4× MSAA** draws with a hardware color resolve, the graph shows multisampled camera attachments and the resolve destination in the same pass. HDR bloom and tone mapping sample the resolved linear color.

In **Crossing Glass Workshop**, the graph shows weighted transparency accumulation, its read-only camera depth, and the three color images sampled by the resolve.

With ASCII glyphs enabled, the graph shows the reduced cell color and the **ASCII glyph resolve** that writes the full viewport image. Depth mode also shows the sampled camera depth input.

For a straight-alpha viewport, **premultiply viewport alpha** runs after rasterization, any FXAA filtering, and any screen overlays. It writes the image sampled by the editor compositor.

In **Profiler → GPU memory**, select **Sample GPU memory** to read the wgpu allocator totals and the driver process budget where available. `inspect_gpu_memory` takes a fresh snapshot in the visible editor. `inspect_profiler` returns the cached snapshot under `gpu_memory`, and `clear_profiler_samples` clears it.

Use `start_export` with a `request` containing a `player` path and a `mode` object. Use `{"kind":"preflight"}` to validate, or `{"kind":"export","output":"standalone","profile":"checked"}` to export. Relative paths resolve from the project directory. Use `inspect_export` for progress and the installed package receipt, and `cancel_export` to stop before installation. Use `launch_export` with optional `scene`, `frames` and `mute` inside its `request`. Use `stop_export_player` to end the editor-launched session.

The optional export request `target` accepts `current_host`, `windows`, `linux`, or `macos`. An explicit platform must match the host running the editor. An empty or omitted `player` uses the player beside the editor.
