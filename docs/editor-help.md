# Editor Help

These workflows are available in Zeph3D under **Help > Find a workflow** and from the Projects screen. See the [editor guide](editor.md) and [documentation index](README.md) for longer examples.

## Create or open a project

Choose New project and pick a folder, or open an existing project from Recent projects. New projects use project.zephproject with separate scene files. Drop a .zephproject file onto the editor to open it. Enable Initialize a local Git repository when creating a project if you want to track changes. Use File > Close Project to return to Projects.

## Find editor docks

Search for a dock by name, such as Hierarchy, Inspector, or Assets. In an open project, use Open to reveal it. Use Window > Panels to show or hide docks. Drag a tab to rearrange it, or use Window > Restore default layout to bring back the default docks.

## Customize keyboard shortcuts

Open Edit > Keyboard shortcuts to jump to Editor Preferences > Shortcuts. Filter by command, group, or key combination. Type a binding and choose Apply. Clear a binding to unassign it.

## Play the Character Starter

Choose New project and select Third Person. Press F5, cross both pads, then press E at the beacon. Hold right mouse to look. R returns to the activated checkpoint. Open Pause > Course Guide to see a custom full-screen page. In Scene Settings, expand Character and World colliders to inspect the trigger layers.

## Bind a HUD label to a gameplay variable

Create an Integer, Toggle or Text gameplay variable in Scene Settings. Choose the HUD label and open Gameplay text. Select the variable, then Apply binding. Play to see changes from trigger connections and scripts. Select Static text to restore the label's authored text.

## Connect a trigger to a HUD label

From F1, choose Start pad trigger and open Trigger events. Its On enter connection adds 1 to score once per Play in the Third Person template. To wire your own trigger, declare a gameplay variable in Scene Settings and display it on a HUD label. Then choose Add connection and Apply connections on the trigger. Pick On exit or On interact for other character events.

## Make a button change a gameplay variable

Open Scene Settings and search for Gameplay button actions. Name an action and choose a variable and value. Add the action, select a button in Runtime UI, and pick it under Action. Apply the widget and press the button in Play.

## Create an entity

Use the Add button in Hierarchy and search for the kind of object you want to make. Select an entity and use Add Component in the Inspector to give it more behavior. Select a group first to add a child inside it.

## Navigate and edit the viewport

Click an entity to select it and drag a gizmo handle to edit. Escape cancels the drag. Alt + drag orbits, middle drag pans and the wheel dollies. Hold the right mouse button to look around and fly with WASD, Q and E.

## Import and place an asset

Drop a glTF or GLB from your file manager onto the viewport to import and place it in one step. Use Assets to import other files or to drag an existing mesh into the scene. You can also drop assets onto compatible Inspector fields.

## Reimport a changed asset

Edit the managed copy under your project's source folder. Choose Review changes to see the affected assets and their changed inputs. Confirm Reimport to rebuild them. The viewport refreshes in place. To review one source, select it in Asset Sources and use Details > Reimport changed dependents.

## Run commands in the Console

Open **Console**, type `help` at the bottom, and press Enter. Find objects with `entities beacon` or type part of an entity name after `select` and press Tab to fill its ID. Try `move 1 0 0` to move the selection or `set translation.x 4` to set a local coordinate. Search `actions <filter>` for more commands.

## Keep a Follow camera clear of walls

Select a wall and choose Add Component > Camera Obstacle. Select the placed camera, set Motion to Follow and pick a Follow target. Enable Camera collision and choose Apply follow. In Showcase > Camera Motion Workshop, use Look through on the Follow camera and move the wall sideways to see the distance change.

## Reuse an imported model as a prefab

Select the imported model or its branch and choose Save selection as prefab. The original branch stays in the scene. If nothing is selected, open the Hierarchy and select the branch first.

## Place and edit linked prefabs

Drag a saved prefab from the Prefabs dock into the viewport to make a linked copy. Edit a linked member and use Apply to prefab to share its change with the other copies.

## Change the sky, lighting, or terrain

Open Scene Settings and search for Environment, Lighting, Post-processing, or Terrain. Add terrain before choosing Sculpt terrain in the viewport. In Environment, select an imported panorama to use it as the scene background.

## Build a title screen, menu, or HUD

Open UI Design and choose Blank, HUD Overlay, or Title Screen. Title Screen starts with title, credits, and Settings pages. Pick a gameplay scene to wire Start. Edit the title and credits in Inspector, then use Test UI to try page changes and scene travel at the selected canvas size.

## Create another full-screen page

Open Runtime UI, choose a custom page in the preview selector, and select Duplicate page. Give the copy its own page ID. Edit the copied widgets and set the Action of a button on another page to open the copy. A Back action returns to the page that opened it.

## Preview a particle emitter

Select Checkpoint sparks under Checkpoint beacon in the Third Person template, or choose an emitter in Particle Foundry. In the Inspector, choose Preview particles. Pause the preview to edit its time. Change emitter values and choose Apply emitter to update the effect. Stop clears the preview.

## Write a Luau script

Select an entity and choose Add Component > Luau Script. Choose Create Script, name it, and select Create & Attach. Use Edit Script to open it in Scripts. Choose Save Script before pressing F5. Stop and restart Play after saving script changes.

Scripts > New Script creates an unattached file. Desktop builds with bundled Luau Tools start them automatically when you open a Luau file. Use Ctrl+Space for suggestions and Problems for diagnostics. In a source build, use Enable Luau Tools after putting luau-lsp on PATH.

## Write gameplay in Rust

Select an entity and choose Add Component > Rust Script > Rust Script… > Create Script. Scripts opens the new Rust crate. Select Build & Play to compile and attach it. Save the project to keep the attachment. Use Build Output for compiler messages and select a linked location to jump to the source.

Open other .rs files under the crate's src/ folder from Files. Rust Tools uses their open edits for completion and diagnostics. Build saves open files in the crate. Ctrl+Space opens suggestions, and Problems links to errors. Insert… on the crate entry point adds Zeph3D API helpers and Inspector property declarations.

Use New Module… with a Rust script open. The editor creates the .rs file, opens it, and declares it in lib.rs. Choose Save lib.rs & Create when the entry file has unsaved edits.

Use Ctrl+K to find a Rust file by name or path, or Ctrl+Shift+F to search its source and jump to the matching line. Find in Files includes unsaved buffers.

## Map movement and controls

Open Input Map to review the project's action IDs and their keyboard, mouse, controller, and touch bindings. To record touch, choose **Add binding > Touch (record gesture)** or **Press to bind** beside a touch binding. Start a contact in the prompt, then tap or drag and release.

## Change player graphics settings

Open Project Settings > Player for Shadows, VSync, frame limits, and upscaling. Use the dropdown next to Run current scene externally to try a launch preset. NVIDIA feature availability depends on the selected backend, GPU, and installed runtime.

## Profile a slow scene

Open Profiler with the viewport visible to see FPS, timing, and submitted work. Try the viewport quality controls for editing heavy scenes. Use an uncapped standalone run when measuring the game itself.

## Commit project changes with Git

Open Commit, save your edits, then stage the files you want or select Stage All. Select a file to review its changes in Git Diff. Write a commit summary and commit the staged files.

Open Git History to browse and filter the latest commits on the current branch. Select a commit to read its description, copy its hash, or open a changed file in Git Diff.

## Export a standalone game

Choose Project > Export project, set the output folder, then validate dependencies or export. Use Open package folder or Run package when the export finishes.

Save a named preset to reuse the target, output folder, build profile, and runtime options in this workspace. Check readiness to review the player, destination, and optional NVIDIA setup. Use an editor and player on the selected target platform, then use Checked to run the packaged player's project check before installation.
