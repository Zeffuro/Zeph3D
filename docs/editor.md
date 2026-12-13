# Editor guide

Start here for project management, entity editing, reusable scenes, Play and export. Use the [Runtime UI guide](runtime-ui.md) for title screens or the [Assets guide](assets.md) for imported content.

[Documentation](README.md) / [Zeph3D](../README.md)

Open **Help → Documentation** for the online manual or **Help → GitHub** for the engine repository. Both links are also available on the **Projects** screen.

## Start with a playable project

On the Projects screen, choose **New project**. Pick **Top-Down 2D** to guide a robot to a relay, **Paper Grove Trail** to walk among flat trees in a 3D world, or **Third Person** for the pickup course below. Each gives you an editable game. Press **F5** to play and **Shift+F5** to return to editing. [Build a 2D scene in any project](#start-a-2d-scene) · [Change a tree or move the finish flag](../projects/showcase/PAPER_GROVE_TRAIL.md)

Hover over the toolbar’s **Play** button to see which scene will start. The project header names the scene the game is running, including after an in-game scene change. Stop returns you to the scene you were editing.

1. Choose **New project** from Projects or **File → New Project…** from the editor. Edit the prefilled name and check the folder. The suggested folder follows the name and uses the parent of your last created project when available. On Windows, **Browse…** chooses a different parent. Edit **Project folder** directly to use an exact path. Select **Third Person**, then choose **Create project** or press **Enter** from a text field.
2. Press **F5**. Hold the right mouse button to look around and move with WASD relative to the camera. Cross both pads to collect the gold pickups. Watch the HUD counter. Press **E** near the beacon to activate the checkpoint, then **R** to respawn at it. Open **Pause → Course Guide** for the course controls or **Pause → Settings** to try UI scale and control hints.
3. Select **Course Objective** in the Hierarchy to edit the [Gameplay State Machine](gameplay.md#author-gameplay-states-in-the-inspector) that updates the HUD hint as you collect pickups. Select either pad's trigger to edit its [pickup counter connection](gameplay.md#connect-a-trigger-to-a-hud-label). Use **Scene Settings → Character** to adjust movement or camera. In **Prefabs**, use the linked course marker to place another beacon. Open **Runtime UI** to [make your own full-screen page](runtime-ui.md#add-a-custom-full-screen-page), or select **Checkpoint sparks** to [preview its particles](#author-particle-emitters).
4. Stop Play and save your changes. Open **Project → Export project…** to validate and export, then use **Run package** in the Export window to try it.

## Find scenes, objects, scripts, and text

Open **Search Everywhere** with **Ctrl+K** (**Cmd+K** on macOS), the toolbar magnifier, or **Edit → Search Everywhere**. Type a name or ID, then use the category filters to narrow the results. Scene and path details distinguish results with the same name. Select a result with the arrow keys and press **Enter** to open it. **Edit → Editor Preferences → Shortcuts** also offers an optional **Double Shift** gesture.

Use **Ctrl+Shift+F** (**Cmd+Shift+F** on macOS) to search literal text in Luau files, Rust crate source files, and UI captions. Open script buffers are searched with their unsaved text. A script result opens at its matching line. Select a UI caption result and choose **Edit Text** to focus its Inspector field. Enter applies a single-line edit, and the normal Undo action restores the previous caption.

## Import a model and reuse it

1. Drop a glTF or GLB from your file manager onto the **Viewport**. Extract ZIP downloads to a folder first and keep referenced files in their original relative folders. The editor imports the model and its dependencies and places the new entity where you release.
2. The new entity opens in the Inspector with its cooked materials. To raise the visual while leaving its pivot in place, choose **Add Component → Visual Offset**. Click **Y** once, enter a height, and press **Enter**.
3. Select the entity, press **F1**, search for **make prefab**, and choose **Save selection as prefab…**. Drag the saved prefab out of the **Prefabs** dock twice to place linked copies.
4. Expand the first copy and change its member’s **Translation Y**. Change **Scale Y** on the second member, then scroll to **Apply to prefab** in the Prefabs dock. Both copies inherit the new scale, and the first keeps its own height.
5. Save and press **F5** to check the layout in Play. Stop Play before exporting.

### Paint a terrain path

1. In a 3D viewport, choose **Add terrain** if the scene has none. Choose **Paint terrain**, then **Add layer**. The first layer is **Dirt**.
2. Drag over the terrain. **Radius** shows how far the brush reaches and **Opacity** controls each pass. Use **Erase** or **Shift+drag** to reduce the selected layer's coverage. Undo restores one stroke at a time.
3. Use **Brush shortcuts** to find the radius and opacity gestures. **Escape** exits the brush. Press **F5** to walk the painted ground, then save before exporting.

Under **Scene Settings → Terrain → Paint layers**, edit the name, color and roughness of a layer, then choose **Apply terrain**. Terrain supports up to four color layers. Paint blends across nearby terrain samples and leaves the sculpted heights and collision surface in place.

### Compose a controllable character

Choose **Add Component → Character Controller** on the root you want to control. You can put the model on the root or add it as a child of a **Group**. Select the root and choose **Fit Capsule to Visual**. A single cube or model fits immediately. If the character also has a hat or weapon, choose the body from the list. The action sets **Capsule height** and **Feet offset** from the body’s position, rotation and scale. The capsule stays centered horizontally on the actor. Adjust **Capsule radius** for the width you want. Fitting preserves the radius when it fits inside the new height.

Select the current controller to change **Actor root** in its Inspector. Disable Locomotion and Foot Placement first if they have assigned visuals. **Input Map** opens the project's bindings. **Orbit Camera** controls the built-in Play camera.

Choose **Shape → Box** to set full **Width**, **Height**, and **Depth** along the world X, Y, and Z axes. The collision box stays aligned to those axes while the visible character turns. **Feet offset** sets the bottom of either shape.

Add terrain for a sculpted level. In **Select**, dropped models sit on their rendered base. For a flat level, use **Add root → Floor**. In a 3D scene, the Floor has a **Box Collider 3D** in its Inspector and is solid in Play. A plain **Cube** can be made solid by adding the same component. You can group solid surfaces under a fixed parent. Existing scene Character colliders are under **Scene Settings → Character → World colliders**.

For a prop that should fall, give it **Rigid Body 3D** and **Box Collider 3D**. [Make a 3D crate fall](gameplay.md#make-a-3d-crate-fall).

Use **Grid** in the viewport toolbar to show the construction grid. The spacing beside the checkbox uses metres in 3D scenes and scene units in 2D. New editor profiles show the grid by default. Change it in the viewport, **View → Construction grid**, or Preferences. Zooming out can widen the visible spacing, and enabled move snapping makes the grid follow the chosen increment.

To use a fixed or Follow camera, place a **Camera** through **Add root** and select **Use for Play** in its Inspector. Its lens and **Follow target** are editable on the Camera entity. With **Camera yaw** movement, WASD follows the chosen camera's horizontal facing. **Use automatic Play camera** restores the built-in orbit rig required for Story Shots.

To give the player a goal, choose **Add → Gameplay → Goal / Finish**. Choose **Two posts** or **Cube**, set the position and review the HUD and Restart options. Select **Goal** in the Hierarchy to edit its **Box Trigger 3D**. Expand it to edit individual posts. In Play, reach the marker to complete the goal. **Pause → Restart** resets the scene when the action is available. [Goal setup and trigger editing](gameplay.md#make-a-finish-marker)

For a longer first-person walk along the Z axis, select **Floor** and increase **Transform → Scale Z** from 8 to 16. This extends the ground beyond the finish.

Press **F5**, click the game view and use **WASD** to move. For a game that uses jumping, enable **Jump** in the Character Controller. You can also opt in with **Enable Jump** when creating a Third Person project. The default binding is **Space**. Right mouse drag orbits the automatic camera. Adjust walkable slope, step height, and ground snap under **Character Controller → Terrain Movement**. The automatic camera checks the same world collision geometry. Under **Scene Settings → Character → Camera rig**, **Obstruction response** offers **Pull in** and **Raise when close**. The raised view tries a higher angle when the camera would otherwise get too close and returns to the requested angle when clear. Save, then run a **Checked** export to test the result outside the editor.

A jump from a moving platform carries the platform's motion into the air. You can still steer, and a landing clears the inherited motion.

### Set up Idle and Walk

Set **Jump source** to **State Machine** to [choose when the actor requests a jump](gameplay.md#request-a-motor-action-from-a-state).

For skeletal animation, import a GLB containing a skinned mesh with named, in-place clips. Put its visual on the controller root or a child. Use **Add Component → Animation State Machine** on the visual to author your own states. For a walking preset, open **Character Controller → Locomotion**, choose the skinned visual and its **Idle clip** and **Walk clip**, then choose **Enable Locomotion**. Movement blends into walk, and stopping or hitting a wall blends into idle. **Fall clip** is optional and can play when the actor walks off a ledge. **Jump clip** is available when the controller has Jump enabled. Orient child visuals to face local **−Z**.

For a biped on slopes or steps, expand **Character Controller → Foot Placement** on the actor root. Choose the skinned visual that uses Locomotion or an Animation State Machine. Check the suggested pelvis and ankles, then choose **Enable Foot Placement**. You can also select the joints directly. Each ankle needs a knee and hip in its parent chain, and both hips must descend from the pelvis. Older cooked assets show joint numbers. Importing the original GLB with the updated cooker makes its joint names available. During Play, Foot Placement adjusts the sampled pose to nearby walkable surfaces and releases when airborne. Movement, step height, and collision still come from the Character Controller.

### Author animation states

Select a skinned visual or a Sprite with animation clips in the Hierarchy. In the Inspector, choose **Add Component → Animation State Machine**. The **Author an Animation State Machine** result in **F1** can open the same picker. Zeph3D starts the machine with the visual's current clip when it has a unique name. In **Visual → Animation State Machine**, name your states, pick their clips, and choose whether each clip loops. Set **Playback speed** on each state. For example, 0.5× plays half as fast and 2× plays twice as fast. **Clip finished** follows the clip's playback speed. Transition crossfade durations are measured in seconds of Play.

If built-in Locomotion drives the selected visual, **Add Component → Animation State Machine** converts its configured clips into editable states. The same action is available under **Visual → Animation State Machine → Switch to Animation State Machine**. Idle and Walk gain movement-speed transitions. An assigned Fall clip works with Jump off. An assigned Jump clip becomes a Rise state when the controller has Jump enabled. The Character Controller keeps its facing and Foot Placement settings. Converted states start at 1×. Undo restores the previous Locomotion setup.

Open a transition row to edit its source, destination, condition and optional crossfade. **Action pressed** uses a Gameplay action from **Project Settings → Input Map**. **Variable equals** compares a declared scene or game value. **Clip finished** switches from a one-shot clip. The first matching transition from the current state wins. Use **Earlier** and **Later** to change priority.

To let a script drive a single visual, add a Toggle or Number under **Transition inputs**. Set its starting value, then choose **Transition input equals** on a transition. In the script's Inspector, assign that visual to an Entity field. Luau and project Rust can read the visual's active state and change its input values during Play. Each copy of the visual starts with its own defaults. [Script examples](script-api.md#another-entitys-animation)

A skinned visual on or below a Character Controller's actor can also check **Controller grounded**, **Controller airborne**, **Airborne outside autostep**, **Horizontal speed**, and **Vertical speed**. Use **Airborne outside autostep** on a Fall transition to keep the current animation while the capsule crosses a climbable step. Locomotion conversion uses this condition for descent. To update an existing graph, open each transition into Fall and change **Controller airborne** to **Airborne outside autostep**.

**Add AND condition** makes a transition require every listed condition. For example, enter a walking state when the controller is grounded and horizontal speed is above 0.2 m/s. Return to standing at or below that speed. Horizontal speed measures movement after collision, relative to the surface carrying the character. Vertical speed is positive on the way up and negative on the way down.

For a walking character with Jump off, use states such as `Stand` and `Walk`. Use **Facing → Face movement** on the Character Controller to turn the actor and its visual children with the movement input. To author rules such as a sentry's patrol and alert behavior, attach a [Gameplay State Machine](gameplay.md#author-gameplay-states-in-the-inspector) to the actor. It can write gameplay values that the visual's transitions read.

Choose **Apply state machine** above the state fields to commit the graph as one undoable edit. **Revert** discards your draft. During Play, select the visual in the Hierarchy to see its current state, elapsed clip time and clip progress. An active transition shows its source, destination and progress. When the visual uses a movement controller, the Inspector shows the speeds and ground contact from the last fixed update. **Transition inputs** shows the visual's current Toggle and Number values, including changes from scripts. Pause and step to see when those inputs change. Save the entity as a prefab to place more copies, each with independent playback. Each visual can use the state machine, direct clip playback, or Character Controller locomotion. Clear any direct playback markers before attaching a state machine.

#### Share animation states across visuals

1. On a visual with an inline animation state machine, open **Save as shared graph**. Give the graph a name and choose **Create shared graph**. Its states and transitions become a project asset, and the original visual keeps its clips.
2. Select another skinned visual or animated Sprite. In **Visual → Animation State Machine**, choose that graph under **Source** or drag it from **Assets → Animation Graphs** onto **Source**.
3. Use **Clip bindings** to match each graph slot to a clip on the selected visual. Under **Variable bindings**, different actors can map the same rule to their own scene or game variable. Choose **Apply bindings**.

Each visual has its own current state and clip time. **Shared graph definition → Apply shared graph** changes the rules for every visual using that asset. Use **Bindings for future slots** on the visuals before adding a clip slot to a graph they already use. To edit one visual's graph independently, choose **Source → Inline → Make inline copy**.

For a looping prop, use **Visual → Animations → Animation playback**. If a clip supplies the capsule's movement, configure it in **Scene Settings → Character → Root motion**. See [Root Motion Course and Skin Playback Workshop](#play-and-test-a-scene).

Blank 3D starts in Standard. Compatible scenes can use larger static and animated meshes in Standard and HDR. Choose HDR for its lighting, exposure, and environment options under **Scene Settings → Environment and background → HDR lighting**. If a model exceeds the scene budget on placement, the imported asset stays available in **Assets**.

In an HDR scene, open **Scene Settings → Post-processing → Screen edges** to add outlines at depth changes and surface creases on visible 3D geometry. Adjust the color, opacity, width, or depth threshold. A crease angle of 0 keeps only depth edges. The effect draws behind Sprites and HUD controls and shares the surface pass with ambient occlusion when both are enabled. It works with AA Off, FXAA and 4× MSAA. For Standard, 2D, or Temporal AA, use the per-object Outline component for supported visuals.

To update the model, edit the managed copy or a dependency under your project's `source/` folder. Press **F1**, search for **Reimport a changed asset**, and choose **Review changes…** to see affected assets and their changed inputs. Confirm **Reimport** to rebuild the reviewed assets together. For one source, select the file in **Asset Sources** and choose **Details → Reimport changed dependents**. The editor refreshes the loaded assets in place and preserves unsaved edits and Undo history. During Play, the refresh takes effect when you stop the session. Scene and prefab references keep their asset IDs.

To inspect a cooked asset, select it and open **Details**. **Dependencies** shows files that need attention first and labels the primary source, external glTF inputs and generated material textures. Click a linked filename to reveal it in **Assets** or **Sources**.

## Start a 2D scene

Choose **Top-Down 2D** in **New project** to start with a playable room. Press **F5**, guide the robot around the divider, and reach the amber relay. **Pause → Restart** resets the room. In Edit, use the Hierarchy to change the robot, divider, goal, or camera.

1. Use the **+** beside the scene tabs and choose **2D (XY)** when creating a scene. The scene opens facing the XY plane in an orthographic view. A **Blank 2D** project starts with this same setup. A project can contain both 2D and 3D scenes, and rendering settings belong to each scene.
2. Choose **Hierarchy → Add root → Sprite** and pick a texture. If the project has no textures, the chooser's **Open Assets** action takes you to the texture list. Drop a PNG, JPEG, or KTX2 into Assets, or use **Import files…** on Windows. Select the imported texture and choose **Add Sprite**, or drag it to the 2D viewport to place it at the pointer. To put a sprite under a shared transform, add a **Group** and choose **Add child → Sprite** on it.
3. Select a sprite in the Hierarchy or click its rectangle in the viewport. The Inspector's **Visual** section changes the texture and dimensions. The usual transform, duplicate, and Undo controls work on sprites.
4. To move a character with the project's Move actions, select its entity and choose **Add Component → Top-Down Movement**. The top of the Inspector offers **Add Character Body 2D** when the body is missing, then lets you choose a **Box Collider 2D** or **Circle Collider 2D**. You can also add each component directly. The sprite can be on the same entity or a visual child. Add a collider on an obstacle to make it solid. The selected collider outline shows its size and offset independently of the sprite.
5. Press **F5** and use **WASD**. **Project → Project Settings → Input Map** changes the movement bindings. Stop Play and choose **Add → Gameplay → Goal / Finish** to preview a 2D sensor, goal state and HUD options. Use **Trigger events** to edit the sensor connection. [Wire an existing sensor to a HUD label](gameplay.md#make-a-2d-goal-with-a-sensor)
6. For a separate view, add a **Camera** from the Hierarchy and select **Use for Play** in the Inspector. Keep **Motion → Fixed** for a stationary view, or choose **Follow** and set the character as the **Follow target**. Save and run a **Checked** export to try the scene outside the editor.

### Place a Sprite in a 3D scene

Select a texture in **Assets** and drag it onto a surface in the 3D viewport. The point you drop on anchors the center of the Sprite. For a tree whose trunk ends at the lower edge of the image, raise the Sprite by half its height to put the trunk on the ground. **Add Sprite** places it at the editor camera’s target. To attach it to another entity, select the parent and use **Hierarchy → Add child → Sprite**. Under **Visual → Facing**, choose how its image turns.

- **Fixed** keeps the image in the Sprite’s local XY plane. Use it for a sign attached to a wall.
- **Face camera upright** turns a tree or standing character toward the viewer around the world’s vertical axis. From straight overhead, you see its edge.
- **Face camera** also tilts toward a high or low camera. Use it for a glow or marker that should stay visible from above.

Facing changes the picture. The entity, its children and its collider keep their authored placement. A Sprite can share a small 3D scene with meshes in Standard or HDR. In HDR, solid pixels participate in scene depth and exposure, and transparent cutouts show the world behind them. Scenes that require indexed mesh rendering currently lack this Sprite path. [Try Paper Grove](../projects/showcase/paper-grove.project.json)

To try this in a game, choose **New project → Paper Grove Trail**, give your copy a name and folder, then choose **Create project**. Press **F5** and use **WASD** to walk between the upright pines to the red flag. The guide shows how to move a tree and change where the trail ends. [Edit the trail](../projects/showcase/PAPER_GROVE_TRAIL.md)

### Animate a sprite sheet

Select a Sprite in the Hierarchy and assign its sheet under **Visual → Asset**. Open **Sprite Animation** and choose **Add sprite animation**. Name a clip, set its frames per second, and set the cell size, spacing and margin to match your sheet. Click the frames in playback order. For an irregular sheet, add a rectangle and enter its pixel bounds. Select a frame to see its preview. Choose the **Starting clip** and apply the sprite animation.

### Animate separate images

Extract the PNGs and drop them together into **Assets**. Place one as a Sprite, then select that Sprite in the Hierarchy. Under **Sprite Animation → Add sprite animation**, name the clip `Walk` and choose **Separate images**. Use **Add image frame** to pick `character_beige_walk_a` and then `character_beige_walk_b` from the Kenney New Platformer Pack. Select a frame to preview or reorder it. To replace that frame, choose another **Frame texture** or drag a texture from Assets onto the field or thumbnail. The field also works with previews turned off. Choose **Apply sprite animation** and press **F5** to play.

For gameplay-driven animation, select the Sprite and choose **Add Component → Animation State Machine**. Assign a named clip to each state. On a Sprite below **Top-Down Movement**, use **Movement speed** above your threshold to enter a walk state and at or below that threshold to return to idle. Movement speed measures how far the actor moved after collision. Sprite transitions switch clips immediately. The 2D scene can share a project with HDR 3D scenes.

## Edit the Showcase

Open `projects/showcase` in Zeph3D Editor. Search for a scene in the **Scenes** panel and open it. Press **F5** to start Play. Edit the title, background, or camera from **Scene → Scene Settings**. **Undo** and **Redo** work on authored changes. **Save copy** writes a new manifest. See [Showcase walkthroughs](showcase.md) for more examples.

The menu bar sits above the project title. **File** handles documents and export, **Edit** holds history and shortcuts, **View** manages panels and camera, and **Scene** holds authoring and Play commands.

Open **Edit → Keyboard shortcuts** to jump to **Editor Preferences → Shortcuts**, or press **F1** and search for “keyboard shortcuts.” Filter by command, group, or key combination. Type the new shortcut and choose **Apply**, or clear the field to unbind it. To change the game's controls, use **Project → Project Settings → Input Map**.

Use **Add root** or **Add child** in the Hierarchy to search entity presets. Choose **Group** for a transform-only entity. The catalog also offers blockout geometry, particle emitters, Luau script holders, and attached point and spot lights for HDR scenes. Choose a result to create and select it in one undoable edit. **Add UI** adds controls for the current page to the same Hierarchy list.

To try the live transform preview, open **Editable Entity Workshop**, select **Beacon**, and drag an axis in **Move** mode. **Inspector → Transform → Translation** shows the local values during the drag. Release commits one undoable edit, and Escape cancels the drag.

An entity scene supports up to 10,000 hierarchy nodes, including expanded prefab members. Geometry, prefab definitions, and gameplay systems have their own budgets.

Open **Depth-Tested Cube**, **Parented Cube Transforms**, or **Cooked glTF Beacon** and choose **Edit → Find Action → Convert Demo Geometry…** to make its objects editable. The preview lists the entities and their parents. Convert freezes the current pose as one undoable edit. Save writes the converted scene to disk.

In the same workshop, drag a number under **Inspector → Transform** or **Visual Offset** to preview it in the viewport. Release commits one edit. Escape restores the original values, including mixed selections. Visual Offset moves the rendered mesh in local space while the pivot and child transforms stay in place. Use **Add Component** to attach it to other entities.

Select **Right Marker** and try **Inspector → Shared Visual**. Choose **Beacon** under **Source entity** to reuse Beacon's base visual, or choose a cooked **Mesh** to override it. The marker keeps its own transform. **Default** clears a field. Include the source entity when copying the marker to another scene or capturing it in a prefab.

**Project → Migrate component schemas…** previews supported upgrades and writes a new manifest beside the original. Open that copy to continue editing with the newer schemas. `zeph-edit migrate-components <project> [--output <manifest.json>]` offers the same workflow from the command line.

Select **Beacon**, change a **Visual Offset** axis, and click **Reset XYZ**. Attach Visual Offset to another entity and select both to try **Match active XYZ**. It copies the active entity's coordinates in one Undo step. Both controls come from the Showcase Tools extension.

## Workspace and project settings

Drag a dock tab or divider to rearrange the workspace. Use **Window → Panels** to reopen a dock, **Window → Restore default layout** to reset the layout, or **View → Focus viewport** to fill the workspace with the scene. The editor saves layout preferences beside the project in `.zeph-editor-layout.json`.

Launch `zeph-editor` without arguments to browse for a project or choose one from Recent Projects. The Windows editor opens as a graphical application.

Open **Project → Project Settings** to edit the project name and default scene or open the Input Map. Open **Edit → Editor Preferences** to choose a color scheme, a bundled or custom font, viewport anti-aliasing, or enabled extensions. These preferences are local to the workspace. **Window → Panels → Plugin Tools** opens tools from enabled plugins. The included **showcase-tools** plugin provides **Insert marker** and **Register signal recipe** in both that panel and Find Action. Its marker has a **Marker size** field in the Inspector.

## Install a local extension

In Showcase, open **Editor Preferences → Extensions**. Enter `source/survey-tools.zephextension.json` and choose **Install package**. The sample requires a Wasm-enabled editor and the enabled Showcase Tools extension. Press **F1** and open **Survey Tools**, then choose **Place survey beacon**. The same command is available in Find Action and takes one Undo step.

Select the beacon and change **Height** under its Rust Script properties. Press **F5** to see the actor move to that height. The extension checkbox controls its editor dock and command. Existing beacons keep their authored properties, and Checked export includes their referenced Wasm behavior.

Install `source/asset-review.zephextension.json` from Showcase to try **Asset Review**. Open it with **F1** and choose **Scan asset sources**. If a managed import's source files have changed, select its cooked asset to see the changed inputs. **Show in Assets** opens that asset's details. Use **Assets → Sources → Review changes…** when you're ready to reimport.

**Window → Plugin Panels** opens the named panels contributed by enabled plugins. You can also find them by name with **F1**. **Scene Summary** is a named panel from the included plugin. Move its tab or dock it alongside any other editor view. Save the layout to restore it next time.

Each settings panel opens in a resizable window and is focused if already open. **Dock in workbench** moves it to the main workspace, and **Undock** in the tab's context menu moves it back. Project Settings shares the editor's undo history and has a **Save project** button. Open **Gameplay Catalog** there to author project-wide items, quests and dialogue. [Gameplay Catalog guide](gameplay.md#author-shared-items-quests-and-dialogue)

Direct control uses `tool_window` with `panel` set to `"project_settings"` or `"preferences"` and `operation` set to `"open"`, `"dock"` or `"close"`.

## Entities and viewport navigation

Open **Editable Entity Workshop** to create and select entities in a hierarchy. The entity inspector edits local position, XYZ rotation in degrees, scale, parent and visual. Use a cube, a mesh referenced by the project, or an empty grouping entity. Choose **Keep World** or **Keep Local** when changing the parent. Move an entity's children before deleting it.

Use **Search properties** in the Inspector to find fields by name. Try **transform degrees** or **patrol speed**. Matching sections show their controls while you search. Clear the query to return to your previous section layout. Use **Add Component** to search for new components to attach.

If **Scene Settings** and **Inspector** share a tab strip, selecting an entity in the viewport brings Inspector forward. Click empty space in the viewport to clear the selection and see the scene properties there. A separately docked Scene Settings panel stays visible.

Open **Editor Visibility Workshop** to try the hierarchy's eye and lock controls. Hiding an assembly hides its descendants in the editor viewport. A locked entity stays visible and blocks picking objects behind it. Play and standalone use the full scene. The `set_entity_editor_state` edit takes `scene`, `entity`, and a `state` object with both `hidden` and `locked` booleans.

Ctrl-click to extend the selection. Mixed transform fields show a dash. Enter a value or drag a field to edit that axis across the selection in one undo step.

Choose **Edit → Duplicate** or press **Ctrl+D** to copy the selected branches and select the new roots. Copies keep their local pose. A copied prefab instance retains its link and overrides. The editor and CLI also accept the `duplicate_entities` edit with `scene` and an array of entity IDs in `entities`.

Use **Edit → Copy** and **Edit → Paste** or **Ctrl+C** and **Ctrl+V** to transfer a branch between scenes or compatible projects. Paste inserts at the scene root with local poses preserved. The direct-control `copy_entities` request returns a clipboard object. Supply it as `clipboard` in a `paste_entities` edit with the destination `scene` and an optional `parent` ID. The destination resolves assets by ID and must have matching linked prefab and recipe definitions.

Click an authored object in the viewport to select it in the hierarchy. Choose **Move**, **Rotate**, or **Scale** and drag the corresponding handles. **Inspector → Transform** updates the entity's local values during the drag, including when the gizmo uses World axes. Release to record one undo step or press Escape to cancel. Choose World or Local axes, an Active or Median pivot, and snapping increments in the viewport toolbar.

Alt-drag orbits, middle drag pans, and the wheel dollies. Hold right mouse to look around and fly with WASD, Q and E. Hold **Shift** to move at three times the current fly speed. Release the mouse button or press **Escape** to end the gesture. **F** frames the current selection when the viewport has focus. **View → Camera → Axis views** offers Front, Back, Left, Right, Top and Bottom orthographic views. The Camera menu also has perspective, free orthographic projection and fly speed controls.

Left-drag the center of the orientation ring to orbit. Click a signed axis to snap to its view, or use the button below the ring to switch projection. The ring moves to avoid visible game UI and the camera preview. If neither side has room, use **View → Camera**.

### Place a camera

1. Frame the shot with the editor camera, then choose **Add root** or **Add child** in the Hierarchy and search for **Camera**. The placed camera starts at the current view.
2. Select the camera entity. Move or rotate it and use **Camera preview** in the viewport toolbar to check its 16:9 view. In **Inspector → Camera**, adjust field of view or orthographic height, then choose **Apply lens**.
3. Use **Align to View** to copy the current viewport position and aim to the selected camera while keeping its lens. Use **Look through** to preview it or **Use for Play** to set it as the scene camera for Play and standalone. Character scenes support fixed and Follow cameras for Play.

The camera follows its parent. **Detach camera** keeps the current shot as a saved view. Detach or remove the camera from the Inspector before deleting its entity.

### Follow a target or animate a camera path

Open **Inspector → Camera → Motion** for a placed camera, or edit a saved camera from **Scene Settings**. Set **Motion** to **Follow** and choose a **Follow target**, a **Look At target**, or both. The first **Follow target** takes effect when selected. Follow can use a world-space or target-relative offset. Position and aim damping are independent and measured in seconds. Use **Apply follow** to save the remaining settings.

In a 3D scene, use **Hierarchy → Add root → Wall** to place a wall with **Box Collider 3D**. Select the camera, assign its **Follow target**, and enable **Camera collision**. With **Collision source** set to **Solid colliders**, click **Apply follow**. The **Obstruction mask** includes all layers by default and can select named layers defined in **Project Settings → Collision Layers**. Use **Look through** to check how the camera responds to the wall.

**Solid colliders** also sweeps sculpted terrain. In a Character scene, **Terrain membership** under **Scene Settings → World and gameplay → Character → World colliders** controls which layers the terrain belongs to. The placed camera uses its own obstruction mask. In a scene without a Character, terrain belongs to all layers.

For a 3D Follow camera, choose **Raise when close** under **Obstruction response** to try a higher view when an obstruction would bring the camera close. The camera sweeps each candidate and pulls in when the higher view is blocked. **Recovery damping** eases the return to the authored offset. **Look At target** controls the framing from the resulting camera position.

For camera-only boxes, choose **Add Component → Camera Obstacle** on each blocker and set **Collision source** to **Camera obstacles**. Existing cameras set up with these boxes keep using them. The obstacle box is centered on the entity and defaults to a local half extent of 1 scene unit on each axis. The entity's model transform positions, rotates, and scales the box. If the parent hierarchy shears the box, collision uses an enclosing box.

The sphere probe starts at the follow target plus **Pivot height** and uses **Probe radius** to keep clearance. The camera pulls in immediately when blocked and returns as the obstruction clears, using **Recovery damping** in seconds.

For a path, set **Motion** to **Path** and create the first key. Navigate with the editor camera, set **Capture time**, and choose **Capture viewport key**. Each key stores a pose and lens. Set how the camera leaves each key with **Hold**, **Linear**, or **Smooth**. Scrub the path in Edit mode. In a static scene, choose **Use for Play** to make the path active and **Repeat in Play** to loop it. Character scenes can use paths for Story Shots. The **Camera Motion Workshop** in Showcase includes both camera setups.

### Reveal a character checkpoint

In a character scene with a checkpoint, save a perspective view from the viewport’s **Camera settings…**, then choose **Use for checkpoint shot**. Enable **Face checkpoint** to turn the character toward the checkpoint on interaction. Set **Checkpoint hold** and **Ease back** in ticks and choose **Apply shot settings**. Use zero for an immediate return. With a positive ease duration, Interact again to begin the return early. Movement and orbit resume when the perspective follow camera takes over.

To animate a checkpoint or Luau shot, set **Motion** to **Path** on its saved perspective view. Choose **Look through** to preview the path, then click a timeline key to select it and scrub to its pose. The path starts when the shot begins and runs for the configured hold. After the final key, the camera holds that pose unless **Repeat during shot** is enabled. An early return starts from the last displayed pose.

Use **Grid** in the viewport toolbar or **View → Construction grid** to show the world axes and line spacing in Edit. With snapping off, base spacing is one metre in 3D and one unit in 2D. With snapping on, the Move grid value sets base spacing. The grid displays coarser multiples as you zoom out. Front and Back use XY, Left and Right use YZ, and Top and Bottom use XZ.

New projects store settings and scene references in `project.zephproject`. Each scene is a separate JSON document under `scenes/` with a stable scene ID. **File → Save** checks for external changes, writes changed scene documents, and updates the index. Keep the referenced scene files with the project when copying it.

Open a project folder or a manifest directly with **File → Open Project…**. You can also drop a `.zephproject` file onto the editor. Folders use `project.zephproject` when present and fall back to `project.json`. The player and packer accept the same source paths. Checked export packages an inline runtime manifest.

**Save As** creates and opens a new manifest beside the current one so it can resolve the same assets. Use a `.zephproject` filename to split an existing inline project into scene documents. **Save copy…** writes a separate manifest and keeps the original open. **Write recovery draft** keeps a separate, bounded copy of committed unsaved changes for manual recovery.

**File → Recent Projects** remembers up to 12 opened manifests, including Save As destinations. An unsaved project prompts before switching. **Remove missing entries** clears stale entries from the list. For automation, use `inspect_recent_projects`, `open_recent_project`, and `remove_missing_recent_projects`. Pass `--state-dir DIRECTORY` before the control flag to persist a separate history for automation. Windowless control uses an in-memory list by default.

Choose **Scene → New scene** to create an editable scene. Open scenes from the **Scenes** dock and switch between their tabs above the viewport. The **Hierarchy** shows the active scene's name above its objects. Each scene keeps its own selection and editor camera.

## Prefabs and recipes

Open **Prefab Workshop** and the **Prefabs** dock to inspect two instances of a nested display. Right-click a Hierarchy entity and choose **Save Branch as Prefab…**. You can also use **Save selection as prefab…** in the Prefabs dock. A saved branch includes its descendants. A single branch uses its root as the placement origin and keeps its root rotation, scale, and child transforms. The original entities remain in the scene.

Search the Prefabs dock and drag a prefab into the viewport. The placement marker shows where the linked instance's anchor will land. To set a parent or name the instance explicitly, select the prefab and use **Instantiate** in the dock.

In **Prefabs → Packages**, enter these two paths on separate lines, then choose **Validate package set** and **Install package set**.

```text
source/marker-kit.zephpackage.json
source/marker-variants.zephpackage.json
```

Place **Signal Tower** from **Recipes**. Replace both paths with their `-v2.zephpackage.json` counterparts and install the set again. The tower's head grows, local overrides carry over, and one Undo rolls back the full upgrade.

Editing a linked member records a local override per property or transform axis. Source changes flow to every instance while preserving those overrides. Use **Revert selected** or **Revert all** to resume following the source, **Apply to prefab** to publish overrides on direct members, or **Detach** to keep the current entities and remove the source link. Save keeps named prefab definitions and instances in the project manifest. The player resolves the same hierarchy.

In the **Prefabs** dock, choose **Recipes → Signal Display** to set beacon height, name, and marker size. **Preview recipe** shows the result in the viewport. Apply it as a **Linked** prefab or choose **Editable entities** for a detached copy. Select a linked placement and choose **Refresh selected recipe** to update its parameters while keeping local edits. The preview lists any fields it preserves.

In **Prefabs → Packages**, enter `source/marker-kit.zephpackage.json` in the showcase, then choose **Validate package** and **Install package**. Select **Marker Kit Display** under **Recipes** to preview and place it. Packages can include prefab and recipe definitions and use cooked meshes already loaded by the project. Upgrades preserve linked instance overrides and reject incompatible exact dependency pins. Save persists the installed versions in the authoring project. Standalone export keeps the prefab contents and referenced assets.

## Play and test a scene

Choose **Play → Play** to run a separate copy of the active scene at 60 ticks per second. Pause to step one tick at a time, then stop to return to the edit session. Click the game view to orbit with the arrow keys, zoom with the wheel, or toggle projection with **P**.

Spawned prefabs appear in the Hierarchy with an instance number. Expand a copy and select its animated visual to see the current clip or animation state and progress in the Inspector. The rows are read-only and disappear when the game removes the copy.

Play **Streamed Spatial Audio** to hear the moving chime. **Pause** suspends output, **Step** moves the emitter silently, and **Stop** releases playback. Use **Mute** in the viewport or **Play → Toggle Play Audio Mute** to change the editor's audio setting.

To keep a position from Play, open **Character and Camera Course**, move the character, and pause. Choose **Apply Positions**, check **Character**, and choose **Apply and Stop**. The dialog shows the local positions before and during Play. Each apply is one undoable edit. Ordinary **Stop** discards gameplay changes.

In **Action Input Workshop**, click the game view to steer with WASD or the arrow keys. Press **R** to reset. Touch dragging steers on touch devices. Use the D-pad or left stick of an XInput controller on Windows or an evdev gamepad on Linux. **Shift+F5** stops Play, **F6** pauses or resumes, and **F7** steps while paused. If the game uses the same shortcut, press **Shift+F1** or click another panel to return keyboard focus to the editor, then use the shortcut. Open **Project → Input Map** to browse gameplay and menu actions, edit their bindings, or apply an All devices, Keyboard, Gamepad or Touch preset. Stop Play before authoring bindings. Save the project to include its revised bindings in an export.

Choose **Add binding → Keyboard** or click an existing keyboard binding. Press a key or hold the modifiers and press the key to capture the chord. The capture includes Insert, punctuation, and the function keys your platform reports.

Choose **Add binding → Mouse**, then click or scroll in the capture area. Hold any modifiers you want in the binding. A wheel direction produces a press and release in the same game tick. On Windows and Linux, choose **Gamepad (press to bind)** to record a button, stick direction, or trigger. Linux reads gamepads through the desktop session’s existing access to `/dev/input/event*`. The **Gamepad** submenu also lets you select a control by name.

To add a project action, enter a name such as `signal_beacon` and select **Add action**. Open its Gameplay row and choose **Add binding**. You can capture a keyboard chord or select a supported gamepad or touch control. Presets keep project actions and their bindings. [Read the action in Luau](gameplay.md#read-a-project-input-action).

The D-pad, stick directions, stick clicks, face buttons, bumpers, Start, Back and triggers can each have their own binding. In the same input context, a specific binding takes priority over a combined default such as **B or Start**. Binding **B button** to a different action leaves Start on the combined binding. Stick directions and triggers act as buttons when they cross their thresholds.

Open **Character and Camera Course** and start Play. Use WASD or arrows to move, **Space** to jump, **E** near the checkpoint beacon, and **R** to respawn. With a gamepad on Windows or Linux, use the left stick or D-pad, right bumper, the top face button, and the left face button respectively. Orbit with **I J K L**, the right stick, or right-drag. Zoom with **U O**, the left and right triggers, or the scroll wheel. Stop Play to change the keyboard or gamepad bindings under **Project → Input Map**. **Escape** opens the pause menu. In the standalone player **Shift+Space** controls transport, including when started with `--paused`. In Edit mode, **Inspector → Scene properties → Character** exposes the motor, camera rig, interaction, respawn, and terrain settings.

In **Root Motion Course**, hold a movement key to advance the stride clip. Its planar translation follows the input direction, and the capsule motor handles collisions, grounding, and jumping. **Inspector → Scene properties → Character → Root motion** sets the cooked animation, root joint, playback rate, distance scale, and looping. **Avatar entity** binds the same clip to a child of the character actor. The robot's limbs and vertical motion follow the clip while the capsule controls where it stands. Select a cooked animation in Assets to change the source. Direct control uses `set_character`, and `inspect_play_frame` reports the clip phase and requested movement.

In **Root Turn Workshop**, hold **W** to turn the robot 90° in place and then walk in the new direction. **Extract root yaw** enables this behavior. Press **R** to restore the starting pose.

**Inspector → Scene properties → Character → Movement basis** chooses World, Actor heading or Camera yaw. Actor heading follows the actor's authored orientation and any extracted clip yaw. Camera yaw uses the Play camera's horizontal facing at the start of each fixed tick. Scene default uses World for ordinary movement and Actor heading when root yaw is extracted. Direct control sets or clears the optional `movement_basis` field in `set_character` using `"world"`, `"actor_heading"` or `"camera_yaw"`.

In **Skin Playback Workshop**, select an entity and choose a cooked rig under **Inspector → Visual → Animations**. Set its clip, blend, speed, and looping under **Animation playback**, then select **Apply playback**. Press **F5** to see two arms play different poses from the same asset. Direct control uses `set_entity_property` with a `skinned` visual.

Each arm has its own **Animation markers** in the Visual Inspector. Markers fire on the primary clip and can launch particles from a joint. During Play, **Animation events** lists the recent events by entity. The standalone player reports them through `--animation-events`.

Play **Arcade Target Range** for an instant directional pulse, **Traveling Pulse Range** to watch the pulse cross the arena, or **Top-Down Ability Trial** for an area burst. Move to change the avatar's facing. The default **F** key or gamepad left bumper activates the ability. **R** or gamepad **X** restarts the trial. The HUD follows the project's bindings. **Inspector → Scene properties → Character → Ability trial** exposes the traveling pulse toggle and speed for Ray abilities, as well as range, cooldown, and target settings.

Play **Navigation and Formations** to move six units around a divider. Left-click to select a unit and right-click to move. Hold **Shift** to add to the selection or queue the move. With the viewport focused, the default **Enter** binding selects all units and **R** clears their orders. In Edit mode, **Inspector → Scene → Navigation board** configures the grid, units, obstacles, speed, and formation seed.

In **Lane Battle**, right-click to move the hero and meet the enemy wave in the gap. Press **F** to burst when hostiles are in range and the HUD shows **Ready**. Reach the enemy core and reduce its health to zero. The default gamepad left bumper also casts. Press **R** or gamepad **X** to restart. In Edit mode, the **Lane battle** section of the navigation board configures both teams, their goals, the core, and the hero's ability and resources.

In **Duel Lab**, start Play and click the viewport to focus it. Player one uses **A/D** to move and **F** to strike. Player two uses **J/L** and **K**. **R** restarts the round. The first two gamepads on Windows or Linux also use separate player slots. The blue overlays show hurt boxes, yellow shows push boxes, and red shows strike boxes. Inspect recent commands in **Input → Duel input history**. Stop Play to edit strike frames, damage, and collision boxes under **Inspector → Scene → Duel frame data**.

## Edit the hierarchy

Select a row in **Hierarchy** and press **F2** to rename it in place. The row’s context menu also offers **Rename**. Press **Enter** to apply or **Escape** to cancel. Drag a row onto its new parent, or onto the **Entities** heading to make it a root. A normal drop preserves its world pose. Hold **Alt** at release to keep its local transform. The hierarchy displays a reason when a drop is rejected. Both edits use the same Undo history as `rename_entity` and `reparent_entity` in direct editor control.

The `reparent_entity` command accepts `"mode": "keep_world"` or `"mode": "keep_local"`. Omitting `mode` keeps the legacy command behavior of preserving local values.

## Projected decals

Open **Projected Decals** in the Showcase to see a stencil on terrain, a bulkhead and a curved mesh. To place your own, add an entity and choose **Inspector → Add Component → Projected Decal**. Assign a cooked sRGB texture. The entity's local X and Y scale set the footprint, and its Z scale sets the depth along local −Z. Rotate the entity to aim the projector. Decals clip to opaque terrain, cubes and cooked static meshes and respect the scene depth.

Direct control uses `set_entity_property` with `component_presence` or `component_fields` for `zeph/projected-decal`. Viewport inspection reports the active projectors and clipped triangle count in `viewport.projected_decals`.

## Animation events and particles

Open **Imported glTF Signal Arm** and expand **Inspector → Animation markers** to edit clip events. A marker uses a unique positive millisecond time within its clip. During Play, **Animation events** lists recent hits from the primary clip, including its loop number and fixed tick. Direct control uses `set_animation_markers` and `inspect.animation`.

```powershell
cargo run --release --locked -p zeph-player -- --scene gltf-signal-arm --animation-events 180
```

In **Signal Burst Workshop**, enable **Particle burst** on a marker and open **Burst settings** to choose its joint, count, lifetime, speed, size and color. **Apply markers** commits the edit. The burst launches from the joint on the event tick and continues in world space. Play and `--animation-events` report how many particles spawned, remain active, or were dropped at the scene limit.

### Author particle emitters

Select **Checkpoint sparks** under **Checkpoint beacon** in the Third Person course, or open **Particle Foundry** in Showcase and select **Ember particles** or **Plasma particles**. In **Inspector → Particle emitter**, choose **Preview particles** to see the selected effect at the editor camera. Use **Pause preview** and **Preview time** to inspect a specific moment. **Restart** starts the effect over. **Stop**, selecting another entity, and entering Play end the editor preview.

Change the seed, birth rate, lifetime, motion, size, or color and choose **Apply emitter** to update the effect. The preview time stays local to the editor. Save the project to include the settings in a standalone package.

Open **HDR Composition Workshop** and start Play to see particles blend through glass under fog and bloom. Click **Pause** inside the HUD to open runtime settings. The HUD retains its display colors when you adjust the scene's HDR profile.

Select an entity and choose **Attach particle emitter** to use the same component in another scene. Motion follows the entity's local axes. Particle size is measured in world units. The seed reproduces the same particles at the same fixed tick. Direct control provides `set_particle_emitter`, `inspect.particle_emitter` and `inspect_play_frame.particles`.

## Sculpt terrain

In a 3D entity scene, choose **Add terrain** in the viewport toolbar to create, frame and start sculpting terrain. In an Orthographic XY scene, use **Scene Settings → World and gameplay → Terrain → Add 3D terrain**, then select **Sculpt terrain** in the viewport. Terrain and 2D physics use separate scenes. Use **Frame terrain** in Scene Settings to bring terrain back into view. Click or drag over the surface and release to commit one undoable stroke. Hold **Shift** as you begin a stroke to lower terrain, or select **Raise** or **Lower** in the tool controls. Hold **B** and drag horizontally with the primary mouse button to adjust radius. Hold **Shift+B** and drag to adjust strength. **Escape** cancels a stroke or brush adjustment. In **Terrain Survey**, enter **Play** and use **WASD** to walk the edited surface.

For a path or patch of ground cover, switch to **Select** and drop a `.glb` mesh onto the terrain. The model uses its cooked materials. Use the grid to space copies or save a group of props as a prefab to place the group again. The terrain supplies the walkable surface. Add a **Box Collider 3D** to a prop when you want it to block movement.

The Terrain section edits the grid's origin, cell size, dimensions, colors and individual sample heights. Width and depth count sample points, with up to 25 per axis within the scene's vertex budget. The project saves heights in X order within each row, advancing along Z. Scenes with a Character component build collision from the saved terrain triangles when Play starts or the standalone scene loads.

Direct control provides the `set_terrain` and `sculpt_terrain` edit actions, the `set_terrain_brush` tool settings, and `terrain_height` and `terrain_hit` queries.

## Bake terrain navigation

Open **Baked Terrain Navigation** in the showcase. In Edit mode, expand **Inspector → Scene → Navigation board** to see walkable and blocked cells. The bake uses terrain slope and the footprints of the board's assigned cube obstacles. After editing the terrain, an obstacle footprint, or the bake settings, choose **Rebuild navigation** before Play or export.

In Play, left-click **Trail Agent** and right-click the ground near the beacon across the divider. **Ctrl + right-click** toggles a temporary blocker. A blocker on a remaining route cancels that order. Issue a new move to route around it. Stopping Play clears temporary blockers.

Direct control provides the `bake_navigation` action and the `inspect_navigation_bake` query. During Play, send `navigation_order` with `{"type":"set_cell_blocked","cell":{"x":7,"z":13},"blocked":true}` or pass `{"type":"toggle_blocker"}` as the `navigation_pointer` intent.

## Profiler and export

Open **Window → Profiler** to capture the visible viewport. Drag the dock divider for more room. CPU viewport update time includes scene extraction, preparation and submission. GPU viewport time covers the encoded viewport commands. These scopes exclude egui composition, presentation and input latency. The panel shows pass order, submitted work and cached textures. **Collider view** switches supported physics scenes to outlines. Capture pauses when the Profiler or viewport is hidden, and the Console keeps a bounded message history.

Use the toolbar's **Run current scene externally** button (**Shift+F6**) to launch the active scene in the standalone player. The adjacent dropdown offers **Run specific scene externally…** (**Ctrl+Shift+F5**), graphics options for that launch, **Open Project Settings**, and **Stop standalone player** during a session. Save pending changes when prompted.

Open **Project → Export project…** to export the current committed revision, including unsaved edits. Enter an unused output folder under an existing parent. On Windows, **Choose parent folder…** places the package under a folder you pick. **Player and runtime options** lets you override the player beside the editor.

**Validate dependencies** runs preflight. **Checked**, the default in the Export window, also runs the packaged player's project check before installation. **Standalone** validates and assembles the package. After export, use **Open package folder** or **Run package**.

Use **Game icon and title…** in Export to open the project's **Branding** settings. Enter a game window title or choose a square PNG under the project's `assets/` folder, then select **Apply branding**. Games use the Zeph3D icon by default. Windows exports also use the selected icon for the packaged executable.

To update an existing package, enable **Replace existing package**. The packer CLI also accepts `--replace`. The output volume must support atomic directory exchange. The receipt shows the folder holding the complete previous package.

On WSL, choose an output folder on the Linux filesystem so atomic installation is available.
