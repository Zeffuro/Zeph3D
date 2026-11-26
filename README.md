# Zeph3D

Zeph3D is a Rust engine foundation with a native ash/Vulkan renderer and a portable wgpu renderer. Both play the same [feature showcase](projects/showcase/project.json).

## Run the showcase

From the workspace root, with Rustup and a graphics driver installed:

```sh
cargo run --locked -p zeph-player
cargo run --locked -p zeph-player -- --backend wgpu
```

The player opens the depth-tested cube by default. Press **Tab** to cycle through showcase scenes. Press **Space** to pause animation, use the **arrow keys** to orbit, use **+** and **−** to zoom, and press **Esc** to close the window. Run with `--list-scenes` to see every scene ID.

Native Vulkan is the default for windowed playback on Windows and Linux. Presentation requires Vulkan 1.3 and swapchain maintenance1 so the player can wait for presentation during resizing and shutdown. Choose `--backend wgpu` for Direct3D 12 on Windows, Vulkan on Linux, or Metal on macOS.

Press **F3** to toggle FPS, frame time, p95, CPU preparation time, and render settings. Start with `--stats` to show the overlay immediately. Add `--gpu-timing` for GPU time. Timestamp readback can affect live FPS, so use a separate headless run for repeatable comparisons.
Use `--size 1920x1080` to request a window size in physical pixels or set the exact size of a headless benchmark.

### DLSS Quality on Windows

DLSS Quality is opt-in for perspective HDR scenes on supported NVIDIA Direct3D 12 adapters. With the Streamline SDK 2.14.16 extracted locally, build the bridge with MSVC and CMake:

```powershell
cmake -S crates/zeph-rhi-wgpu/native/streamline -B target/streamline -A x64 -DSTREAMLINE_SDK=C:/path/to/streamline-sdk
cmake --build target/streamline --config Release
cargo build --locked --release -p zeph-player
```

Place the built `zeph_streamline.dll` and the SDK's release runtime DLLs from `bin/x64` in a `streamline` directory beside `zeph-player.exe`. Run `target/release/zeph-player --scene hdr-lighting --upscaling dlss-quality`. The equivalent typed project or player preference is `"upscaling": "dlss_quality"`. Launch overrides take precedence. If the runtime or backend is unavailable, the player reports the fallback and uses the selected anti-aliasing setting. Timing receipts report requested and effective upscaling.

Use the same runtime for NVIDIA Reflex with `--reflex on` or `--reflex boost`. Reflex works with native-resolution rendering or with DLSS Quality. The default is `--reflex off`. Timing receipts report the requested and effective Reflex modes.

For Frame Generation, use `--frame-generation on --window-mode borderless --upscaling dlss-quality --reflex on` with the current bridge and the SDK's `sl.dlss_g.dll` and `nvngx_dlssg.dll`. The player defaults to Off and keeps the selected upscaling and Reflex modes when Frame Generation is unavailable. Frame Generation pauses while a screen overlay is visible. The final SDK report counts generated frames separately from rendered frames.

## FSR Quality on Windows

FSR Quality is opt-in for supported perspective HDR scenes in the Direct3D 12 player. Build the bridge with MSVC, CMake and the [AMD FSR SDK 2.4.0](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/releases/tag/v2.4.0).

```powershell
cmake -S crates/zeph-rhi-wgpu/native/fidelityfx -B target/fidelityfx -A x64 -DFIDELITYFX_KIT=C:/path/to/sdk/Kits/FidelityFX
cmake --build target/fidelityfx --config Release
cargo build --locked --release -p zeph-player
```

Place `zeph_fidelityfx.dll`, `amd_fidelityfx_loader_dx12.dll` and `amd_fidelityfx_upscaler_dx12.dll` in a `fidelityfx` directory beside `zeph-player.exe`. Use `--upscaling fsr-quality` or set the project or player preference to `"upscaling": "fsr_quality"`. Changing the setting takes effect on restart. The player reports the selected SDK provider and preserves the selected anti-aliasing setting when FSR is unavailable.

## Add a showcase scene

The player loads `projects/showcase/project.json` from disk. Add a scene with a unique ID, a title, a linear RGB background, and a geometry configuration. The existing entries show the version 1 schema. Pair each new visible engine feature with a showcase scene or interaction so it can be exercised from the player.

```sh
cargo run --locked -p zeph-player -- --list-scenes
cargo run --locked -p zeph-player -- --scene triangle
cargo run --locked -p zeph-player -- --project projects/showcase --scene cube --frames 120 --gpu-timing
```

`--frames` advances animation at fixed 1/60-second steps and exits after the requested number of presentations. `--gpu-timing` uses GPU timestamps and waits for readback. `--validation` enables graphics API diagnostics. Native Vulkan validation needs `VK_LAYER_KHRONOS_validation` from the Vulkan SDK or a portable layer installation.

The `hybrid` scene starts at an isometric angle with a cooked mesh and camera-facing sprites in the same world. Press **I** to switch projection, and click an object to select it.

Open **Translucent World Sprites** to see overlapping camera-facing signal rings. **Inspector → Scene → World sprites** edits the position, size, tint and opacity of each ring. The `set_hybrid_sprite` editor action takes a scene ID, a zero-based `index`, and the complete `sprite` object.

Open **HDR World Sprites** to see the rings blend around the beacon before exposure, bloom and tone mapping. Toggle **Inspector → Scene → HDR lighting** to compare the two renderers in the same scene. With **Temporal AA**, the beacon contributes motion history and the rings blend against scene depth after the temporal resolve.

Hybrid sprites share one cooked texture. Set `"alpha_mode": "blend"` for fractional texture or tint alpha. The renderer draws opaque geometry first, then sorts blended surfaces back to front by camera depth. Texture holes pass through selection using the base mip. A hybrid scene using an opaque texture can mix opaque and blended sprites.

The `physics-2d` and `physics-3d` scenes run rigid bodies through the fixed update. Press **D** to show collider outlines and **R** to replay the scene from its initial state.

Open **2D Double Pendulum** or **3D Hinged Platform** to try physics joints. In the editor, **Inspector → Physics hinges** edits body indices, local anchors, 3D axes and collision between the connected bodies. Use **Apply hinges** to commit one undoable edit. **Collider view** also shows the hinge markers.

Open **2D Capsule Colliders** or **3D Capsule and Cylinder Colliders** to try the rounded shapes. In **Inspector → Physics colliders**, choose a body, shape and dimensions, then use **Apply collider**. Capsules and cylinders follow the body's local Y axis. Capsule half height measures from the midpoint to a cap center. Cylinder half height measures to a flat end.

Open **2D Slider Rail and Fixed Payload** or **3D Slider Lift and Fixed Payload** to try the fixed and slider joints. **Inspector → Fixed and slider joints** edits the two body-local frames, contact behavior and optional travel limits. Collider view shows the slider rails in green and fixed frames in magenta.

The `spatial-audio` scene streams a chime from the gold emitter as it moves past the cyan listener. Use `--mute` for silent interactive playback.

The `gameplay-reload` scene moves an ECS actor on each fixed tick. The regular player and standalone exports use statically linked Rust gameplay.

The `hdr-lighting` scene lights the cooked beacon and two material spheres with a moving sun and an environment map. **L** cycles lighting and debug views, **E** switches the environment, and **[** and **]** adjust exposure.

Open **Point and Spot Lighting** to compare falloff and cone edges. In **Inspector → Local lights**, edit position, linear color, intensity and range. Spotlights also have a world direction and inner and outer cone angles. **Apply lights** records one undoable edit. **Preview local lights only** isolates their contribution in the editor. The player also supports `--lighting-view local_lights`.

Open **Local Shadow Workshop** to compare a point light's cube shadow and a spotlight's cutout shadow. Enable **Cast shadows** on a local light and apply the edit. The scene can use up to eight 512×512 shadow tiles. A spot light uses one tile and a point light uses six. **Preview local shadow visibility** isolates the shadow factor, also available through `--lighting-view local_shadows`.

In **Attached Light Workshop**, move **Light Rig** in the Hierarchy to move both lights and their shadows. Use **Attachment** under **Inspector → Local lights** to choose an entity or **World**, then click **Apply lights**. An attached light uses the entity's local position and direction. The `set_local_lights` command accepts the stable entity ID in `attached_to`.

Open **Distance Fog** and expand **Inspector → Fog**. Set the near and far distances, color and strength, then choose **Apply fog**. **Preview fog factor** displays the amount of fog in grayscale. The player exposes the same view as `--lighting-view fog`.

Open **Height Fog** and expand **Inspector → Height fog**. Set the world-space base height, density and half-height, the distance above the base where density drops by half. **Preview fog factor** shows the combined opacity when both fog types are present.

Open **HDR Bloom** to compare bright and subdued emissive swatches. Set Threshold and Intensity in **Inspector → Bloom**, then choose **Apply bloom**. **Preview bloom only** isolates the glow. The player exposes the same view as `--lighting-view bloom`.

Open **HDR Color Grading** and expand **Inspector → Color grade** to adjust Contrast, Saturation, and RGB gain. **Preview ungraded** switches to the original colors for comparison. The player exposes the same view as `--lighting-view ungraded`.

Open **Screen-Space Ambient Occlusion** and expand **Inspector → Ambient occlusion** to adjust the world-space radius and intensity. The AO factor and linear depth views are also available in the player with `--lighting-view ao` and `--lighting-view depth`.

Open **Directional Shadow Cascades** and expand **Inspector → Directional shadows** to edit the split, blend width and far depth. **Preview cascade zones** shows near and far coverage, while **Preview shadow depth** shows the two tiles. The player supports `--lighting-view cascades` and `--lighting-view shadow`.

The `scripted-motion` scene moves three actors through a fixed-tick formation. Default builds run the formation in Rust. Enable `luau` to run the project's script or `luau-jit` to enable native code generation on supported CPUs.

The `plugin-motion` scene shows three shuttles on separate tracks. Enable `wasm` to run the project's WebAssembly plugin. The default player uses the equivalent Rust motion.

The `visibility-grid` scene submits 100 world-space cubes. Orbit or zoom to change the frustum. Capable wgpu adapters cull the cubes in a compute pass and draw the result with indexed indirect instancing. The ash/Vulkan renderer and lower-capability wgpu adapters use the CPU frustum check.

## Verify the showcase

Run the project check for asset loading, fixed updates and scene extraction without a window. Run the graphics smoke to present every scene in that same project through one window per graphics backend. Each scene starts fresh and presents 12 frames by default. `--frames` sets the count per scene in smoke mode.

```sh
cargo run --locked -p zeph-player -- --check-project
cargo run --locked -p zeph-player -- --smoke-all --backend vulkan
cargo run --locked -p zeph-player -- --smoke-all --backend wgpu
```

Benchmarks use a fixed scene or workload to keep timing samples comparable.

```sh
cargo bench --locked -p zeph-rhi-wgpu --bench visibility
```

The windowless visibility benchmark checks that the CPU and GPU return the same instance IDs at 10k, 100k and 1M candidates. It reports the CPU scan, GPU compute pass and GPU submission with completion wait separately.

Use the render benchmark to measure pipeline creation, uniform binding, and command recording separately. Try `--draws 1000`, `10000`, or `100000` with the same warmup and sample counts on each backend. It verifies the complete offscreen image before and after timing.

```sh
cargo run --locked --release -p zeph-bench --features render-bench -- render --backend wgpu --draws 10000 --output target/render-wgpu.json
```

Use `--backend vulkan` for native Vulkan on Windows or Linux. Set `WGPU_BACKEND=vulkan` when comparing both implementations through Vulkan. The render receipt measures CPU operations and excludes submission, GPU execution and readback.

The windowless editor traces exercise the hierarchy and asset browser at 10,000 and 100,000 rows. They record widget timings and allocations separately from a native GPU gizmo drag trace.

```powershell
cargo test --locked --release -p zeph-editor --all-features --bin zeph-editor workbench_ -- --ignored --nocapture --test-threads=1
```

Run the windowless motion trace on an adapter with GPU timestamp support to compare Temporal AA with AA Off. It uses the Moving Indexed HDR Showcase scene and its LDR variant at 4,096 and 65,536 culling candidates. It reports CPU extraction and submission, GPU viewport time, and wall time through GPU completion separately.

```powershell
cargo test --locked --release -p zeph-editor --all-features --bin zeph-editor sustained_indexed_motion_trace -- --ignored --nocapture --test-threads=1
```

Use the dense trace for wider framing and large changes in the positions of the same 65,536 instance slots. It runs both layouts headlessly with HDR and LDR, AA Off and Temporal AA. The receipt reports the cost of generating the redistributed layout separately. The `profile-spans` feature included below adds per-frame CPU timings for shadow tree updates, caster selection, packing, uploads, command recording and queue submission.

```powershell
cargo test --locked --release -p zeph-editor --all-features --bin zeph-editor sustained_dense_indexed_motion_trace -- --ignored --nocapture --test-threads=1
```

### Frame timing and regression checks

```powershell
cargo build --locked --release -p zeph-player -p zeph-bench
$player = (Resolve-Path .\target\release\zeph-player.exe).Path
.\target\release\zeph-bench.exe scene --player $player --project projects/showcase --scene hdr-lighting --backend wgpu --headless --warmup 120 --frames 1000 --output target/hdr-baseline.json
.\target\release\zeph-bench.exe scene --player $player --project projects/showcase --scene hdr-lighting --backend wgpu --headless --warmup 120 --frames 1000 --output target/hdr-candidate.json
.\target\release\zeph-bench.exe compare --baseline target/hdr-baseline.json --candidate target/hdr-candidate.json
```

Headless timing renders at a fixed 960×600, advances the scene at 60 ticks per second of simulation time and waits for GPU timestamps. Use `--backend vulkan` on Windows or Linux to time native Vulkan. Receipts include per-frame samples, build and machine metadata, and project and asset fingerprints. The comparison flags increases of at least 5% and returns exit code 2 for increases of at least 8% in any CPU or GPU p50, p95 or p99.

### Tracy profiling

Build the player with `cargo build --locked --release -p zeph-player --features tracy`. Run the following in separate terminals. The profiling build listens on localhost and records on demand when the collector connects. The bundled client matches [Tracy 0.14.1](https://github.com/wolfpld/tracy/releases/tag/v0.14.1).

```sh
target/release/zeph-player --scene physics-3d --headless --frames 480 --gpu-timing --timings-json target/profile-timing.json --tracy-wait-ms 15000
tracy-capture -a 127.0.0.1 -o target/physics-3d.tracy
```

Set `TRACY_PORT` for the player and pass the same port with `tracy-capture -p PORT` to choose a dedicated port. The trace contains CPU zones, frame markers and a plot of sampled GPU pass durations. Use an ordinary release build for comparable performance receipts.

For GPU verification without a window, capture a whole project in one run or save a single scene as a PNG. Captures default to wgpu. Use `--backend vulkan` for native Vulkan on Windows or Linux. `--capture-tick` selects a fixed update, starting at tick zero by default. `--ascii` applies a color glyph style to the rendered scene.

```sh
cargo run --locked -p zeph-player -- --capture-all target/showcase-images --capture-tick 45 --overview
cargo run --locked -p zeph-player -- --scene hybrid --capture target/hybrid-ascii.png --ascii
cargo run --locked -p zeph-player -- --scene spatial-audio --capture-audio target/spatial-audio.wav
```

Open `overview.svg` in the output directory to see all scenes together. Each thumbnail links to its full-size PNG. Captures preserve existing files. Use a fresh directory for each `--capture-all` run on a filesystem that supports atomic directory installation. On WSL, use the native Linux filesystem for capture directories.

For a moving shot, pass `--camera-path route.json --capture-sequence target/tour --capture-size 1920x1080 --aa taa`. The output is a numbered PNG sequence at 60 FPS. A route uses `version: 1`, a vertical `fov_y_degrees`, and `keys` with increasing integer `tick` values starting at zero. Each key supplies an `eye` position and a `target` in world coordinates. Use the same path with `--headless --frames COUNT --gpu-timing --timings-json FILE` to profile the move, where COUNT includes tick zero and the last key.

Open **Hybrid Mesh and World Sprites** and choose **View → ASCII glyphs → Color** or **Depth**. Depth selects denser glyphs for nearer camera depth and uses the rendered scene color as ink. Cells with no depth draw as blank. The player uses colored 8×10 pixel cells and defaults to wgpu in ASCII mode. Use `--backend vulkan` for native Vulkan on Windows or Linux.

```powershell
.\target\release\zeph-player.exe --project projects/showcase --scene hybrid --ascii
.\target\release\zeph-player.exe --project projects/showcase --scene hybrid --ascii-depth --capture target/hybrid-depth.png
```

Live ASCII and depth PNG captures support Off, 4× MSAA, and FXAA. The editor suspends Temporal AA and the motion-vector view while ASCII glyphs are displayed.

Use `--aa fxaa` for single-sample post-process anti-aliasing or `--aa msaa4x` for four-sample coverage in the player, captures or scene benchmarks. The default is `--aa off`. FXAA filters the scene before screen UI and keeps text sharp. The player reports the effective mode and benchmarks reject a fallback.

Use `--aa taa` for Temporal AA on wgpu. PNG captures render eight samples at the requested pose and read back the final image. Scenes with unsupported geometry or lighting views report AA Off. For benchmarking, use `zeph-bench scene --backend wgpu --aa taa` with the usual workload arguments. Temporal AA receipts time the GPU commands for the full temporal frame.

```powershell
.\target\release\zeph-player.exe --project projects/showcase --scene moving-indexed-hdr --aa taa
```

Audio capture writes a three-second stereo WAV without opening a window or an audio device.

Use the lighting scene to capture shadow depth, compare environment maps, or measure the three lighting passes at a fixed tick. Timed captures report GPU percentiles after warmup and write a single PNG.

```sh
cargo run --release --locked -p zeph-player -- --scene hdr-lighting --capture target/shadow.png --capture-tick 120 --lighting-view shadow
cargo run --release --locked -p zeph-player -- --scene hdr-lighting --capture target/environment.png --capture-tick 120 --lighting-view environment --environment courtyard
cargo run --release --locked -p zeph-player -- --scene hdr-lighting --capture target/timed-hdr.png --capture-tick 120 --gpu-timing
```

## Reload Rust gameplay during development

Build the sample module and open its showcase scene in a debug player. These paths are for Windows.

```sh
cargo build --locked -p zeph-gameplay-module
cargo run --locked -p zeph-player --features gameplay-reload -- --scene gameplay-reload --gameplay-module target/debug/zeph_gameplay_module.dll
```

In another terminal, rebuild the module with `cargo build --locked -p zeph-gameplay-module --features fast` and press **F5** in the player. The actor keeps its position and changes speed. A rejected candidate leaves the running gameplay in place. Use locally built, trusted modules since they execute inside the player process. On Linux and macOS use `libzeph_gameplay_module.so` and `libzeph_gameplay_module.dylib`, respectively.

Add `--capture FILE.png --capture-tick N` to check a module with headless rendering. Build the player with `--release` for standalone export.

## Use Luau gameplay

```sh
cargo run --locked -p zeph-player --features luau -- --scene scripted-motion
cargo run --release --locked -p zeph-player --features luau-jit -- --scene scripted-motion --capture target/luau.png --capture-tick 120
cargo bench --locked -p zeph-luau --bench batch
```

The scene's `script` ID resolves to a UTF-8 `.luau` file in the project assets. The script returns a function that receives the fixed tick and read-only actor rows in `{id, x, y, z}` order. Return a dense array of move rows in the same format. The host checks actor permissions, duplicate moves, and position bounds before applying the batch. Build with the Luau feature you want before exporting the player.

## Use WebAssembly plugins

```sh
cargo run --locked -p zeph-player --features wasm -- --check-project
cargo run --locked -p zeph-editor --features wasm -- projects/showcase
cargo bench --locked -p zeph-wasm --bench startup
```

The `plugin` ID resolves to a core WebAssembly binary under `assets/plugin/`. The showcase's editable source is `projects/showcase/source/shuttle.wat`. Standalone export includes the `.wasm` file and uses the player build you provide.

A plugin exports `abi_version() -> i32` returning `1` and `update(tick: i64)` for the fixed timestep. The `zeph_v1` imports `actor_count()` and `actor_at(index)` enumerate the current actor handles. The host grants `position(handle, axis)` and `move_actor(handle, x, y, z)` separately. Each update runs with a fuel budget, and each instance has its own memory and state. A trap discards the entire move batch and faults that instance.

## Edit the showcase

```sh
cargo run --locked --release -p zeph-editor --all-features -- projects/showcase
cargo run --locked -p zeph-edit -- inspect projects/showcase signal-arm
```

The release command rebuilds the editor from the current source and includes the Lua and WebAssembly Showcase scenes. To reopen that build directly on Windows, run this from the repository root.

```powershell
.\target\release\zeph-editor.exe .\projects\showcase
```

The editor previews the same scenes as the player. Select a scene, step its simulation, edit the scene title, background or camera, and use Undo or Redo. **Save copy** writes a new manifest. The CLI accepts the same semantic commands as a JSON array with `zeph-edit apply PROJECT COMMANDS.json --output MANIFEST.json`.

The menu bar sits above the project title. **File** handles documents and export, **Edit** holds history and shortcuts, **View** manages panels and camera, and **Scene** holds authoring and Play commands.

To try the live transform preview, open **Editable Entity Workshop**, select **Beacon**, and drag an axis in **Move** mode. **Inspector → Transform → Translation** shows the local values during the drag. Release commits one undoable edit, and Escape cancels the drag.

An entity scene supports up to 10,000 hierarchy nodes, including expanded prefab members. Geometry, prefab definitions, and gameplay systems have their own budgets.

Open **Depth-Tested Cube**, **Parented Cube Transforms**, or **Cooked glTF Beacon** and choose **Scene → Convert Demo Geometry…** to make its objects editable. The preview lists the entities and their parents. Convert freezes the current pose as one undoable edit. Save writes the converted scene to disk.

In the same workshop, drag a number under **Inspector → Transform** or **Visual Offset** to preview it in the viewport. Release commits one edit. Escape restores the original values, including mixed selections. Visual Offset moves the rendered mesh in local space while the pivot and child transforms stay in place. Use **Add Component** to attach it to other entities.

Select **Right Marker** and try **Inspector → Shared Visual**. Choose **Beacon** under **Source entity** to reuse Beacon's base visual, or choose a cooked **Mesh** to override it. The marker keeps its own transform. **Default** clears a field. Include the source entity when copying the marker to another scene or capturing it in a prefab.

**File → Migrate component schemas…** previews supported upgrades and writes a new manifest beside the original. Open that copy to continue editing with the newer schemas. `zeph-edit migrate-components <project> [--output <manifest.json>]` offers the same workflow from the command line.

Select **Beacon**, change a **Visual Offset** axis, and click **Reset XYZ**. Attach Visual Offset to another entity and select both to try **Match active XYZ**. It copies the active entity's coordinates in one Undo step. Both controls come from the Showcase Tools extension.

Drag a dock tab or divider to rearrange the workspace. Use **View → Panels** to reopen a dock, **View → Restore default layout** to reset the layout, or **View → Focus viewport** to fill the workspace with the scene. The editor saves layout preferences beside the project in `.zeph-editor-layout.json`.

Open **Tools → Project Settings** to edit the project name and default scene or open the Input Map. Open **Tools → Editor Preferences** for viewport anti-aliasing and extension activation. These settings are local to the workspace. Reset restores the registered defaults. **Tools → Extension panels** shows the enabled contributions. The included **showcase-tools** extension provides **Insert marker** and **Register signal recipe** in Find Action. Its marker has a **Marker size** field in the Inspector.

Open **Project Settings** or **Editor Preferences** from **Tools**. Each opens in a resizable window and is focused if already open. **Dock in workbench** moves it to the main workspace, and **Undock** in the tab's context menu moves it back. Project Settings shares the editor's undo history and has a **Save project** button. Direct control uses `tool_window` with `panel` set to `"project_settings"` or `"preferences"` and `operation` set to `"open"`, `"dock"` or `"close"`.

Open **Anti-Aliasing Edge Workshop** and use the viewport's anti-aliasing menu to compare **AA Off**, **FXAA**, **MSAA 4×**, and **Temporal AA** without restarting the scene. Try **HDR Signal Arm** in Play to see temporal AA on a deforming rig, or **Moving Indexed HDR** to see it on moving opaque and masked panels. Toggle **HDR lighting** in the Scene Inspector of **Moving Indexed HDR** to compare LDR on the same animation. **Indexed HDR Workshop** reuses history as the camera moves over a stable pose. Use **Crossing Glass Workshop** for weighted indexed glass. HDR diagnostic views use the workspace's usual anti-aliasing setting.

Open **View → Motion vectors** and click **Step** in **Parented Cube Transforms**, **Textured Signal Arm**, **HDR Signal Arm**, or **Moving Indexed HDR**. To see the indexed LDR path, turn off **HDR lighting** in the Inspector for **Moving Indexed HDR**. Gray marks stationary geometry, red and green show signed horizontal and vertical movement, and magenta marks rejected history. Use an orbit in **HDR Bloom** to inspect camera motion. The diagnostic uses an unjittered image, and turning it off restores the selected anti-aliasing mode.

Open **Grazing Texture Filtering** and switch **Inspector → Scene → Material anisotropy** between **Off** and **8×** to compare stripe detail at a shallow angle. The scene supports Off, 2×, 4×, 8× and 16×. It applies the limit to trilinear material maps and keeps the declared wrap modes. Authored materials can opt into trilinear sampling with `"trilinear": true`. Direct control accepts `set_material_anisotropy` with `scene` and a numeric `anisotropy` from 1 to 16 using these levels.

Open **Foliage Coverage Workshop**, enable **MSAA 4×**, and use **Inspector → Scene → Alpha-to-coverage** to compare the fern edges with cutoff-only masking. An authored material can opt in individually with `"alpha_mode": "coverage"`. AA Off, shadows, and single-sample AO geometry use the regular alpha cutoff. The scene control is also available as `set_scene_alpha_to_coverage`.

Open **Textured Material Swatches** to compare base color, metallic/roughness, both maps, and constant factors on the same mesh. Assign an existing material through **Inspector → Visual → Material**. Define version 1 materials in the project's `materials` map and reference them from mesh visuals. Base-color maps use sRGB. Metallic/roughness maps use linear data with roughness in green and metalness in blue.

Open **Normal, Occlusion, and Emissive Maps** to compare each role and all five maps together. `normal_texture` uses linear RGB and `normal_scale` controls its strength. `occlusion_texture` uses linear red and `occlusion_strength` controls how much it dims ambient lighting. `emissive_texture` uses sRGB and multiplies the linear `emissive` RGB factor. An emissive factor also works without a map.

Open **Material Cutout and Transparency** to compare cutout holes, overlapping translucent plates, opaque occlusion, and a blended material with detail maps. In a material definition, choose `alpha_mode` as `opaque`, `mask`, or `blend`. `opacity` scales mesh and base-color texture alpha. `alpha_cutoff` controls the mask threshold and defaults to `0.5`. Blended objects sort by camera depth and are intended for layered objects. The Inspector and direct control can assign any of the authored materials.

Open **HDR Entity Workshop** to see those material modes under scene lights and shadows. **Inspector → Scene → HDR lighting** enables the same renderer for supported entity scenes. Set exposure, sunlight, environment and effects in the Inspector, or edit the scene's `hdr` settings through `set_entity_hdr`.

Open **Editable Entity Workshop** to create and select entities in a hierarchy. The entity inspector edits local position, XYZ rotation in degrees, scale, parent and visual. Use a cube, a mesh referenced by the project, or an empty grouping entity. Choose **Keep World** or **Keep Local** when changing the parent. Move an entity's children before deleting it.

Open **Editor Visibility Workshop** to try the hierarchy's eye and lock controls. Hiding an assembly hides its descendants in the editor viewport. A locked entity stays visible and blocks picking objects behind it. Play and standalone use the full scene. The `set_entity_editor_state` edit takes `scene`, `entity`, and a `state` object with both `hidden` and `locked` booleans.

Ctrl-click to extend the selection. Mixed transform fields show a dash. Enter a value or drag a field to edit that axis across the selection in one undo step.

Choose **Edit → Duplicate** or press **Ctrl+D** to copy the selected branches and select the new roots. Copies keep their local pose. A copied prefab instance retains its link and overrides. The editor and CLI also accept the `duplicate_entities` edit with `scene` and an array of entity IDs in `entities`.

Use **Edit → Copy** and **Edit → Paste** or **Ctrl+C** and **Ctrl+V** to transfer a branch between scenes or compatible projects. Paste inserts at the scene root with local poses preserved. The direct-control `copy_entities` request returns a clipboard object. Supply it as `clipboard` in a `paste_entities` edit with the destination `scene` and an optional `parent` ID. The destination resolves assets by ID and must have matching linked prefab and recipe definitions.

Click an authored object in the viewport to select it in the hierarchy. Choose **Move**, **Rotate**, or **Scale** and drag the corresponding handles. **Inspector → Transform** updates the entity's local values during the drag, including when the gizmo uses World axes. Release to record one undo step or press Escape to cancel. Choose World or Local axes, an Active or Median pivot, and snapping increments in the viewport toolbar.

Alt-drag orbits, middle drag pans, and the wheel dollies. Hold right mouse to look around and fly with WASD, Q and E. **F** frames the current selection when the viewport has focus. **View → Camera → Axis views** offers Front, Back, Left, Right, Top and Bottom orthographic views. The Camera menu also has perspective, free orthographic projection and fly speed controls.

Toggle **View → Construction grid** to show the world axes and move-snap spacing in Edit. The grid uses the Move grid value in the viewport's snap controls and displays coarser multiples as you zoom out. Front and Back use XY, Left and Right use YZ, and Top and Bottom use XZ.

**File → Save** updates the open manifest after checking for external changes. **Save As** creates and opens a new manifest beside the current one so it can resolve the same assets. Open a project directory or a manifest directly with **File → Open project**. The player and packer accept either path. **Write recovery draft** keeps a separate, bounded copy of committed unsaved changes for manual recovery.

**File → Recent Projects** remembers up to 12 opened manifests, including Save As destinations. An unsaved project prompts before switching. **Remove missing entries** clears stale entries from the list. For automation, use `inspect_recent_projects`, `open_recent_project`, and `remove_missing_recent_projects`. Pass `--state-dir DIRECTORY` before the control flag to persist a separate history for automation. Windowless control uses an in-memory list by default.

Choose **Scene → New scene** to create an editable scene. Open scenes from the Project dock and switch between their tabs above the viewport. Each scene keeps its own selection and editor camera.

Open **Prefab Workshop** and the **Prefabs** dock to inspect two instances of a nested display. To make your own prefab, select entities in an editable scene and choose **Capture selection**. The prefab includes their descendants and keeps local transforms. Select its definition, optionally choose a parent, and choose **Instantiate**.

In **Prefabs → Packages**, enter these two paths on separate lines, then choose **Validate package set** and **Install package set**.

```text
source/marker-kit.zephpackage.json
source/marker-variants.zephpackage.json
```

Place **Signal Tower** from **Recipes**. Replace both paths with their `-v2.zephpackage.json` counterparts and install the set again. The tower's head grows, local overrides carry over, and one Undo rolls back the full upgrade.

Editing a linked member records a local override per property or transform axis. Source changes flow to every instance while preserving those overrides. Use **Revert selected** or **Revert all** to resume following the source, **Apply to prefab** to publish overrides on direct members, or **Detach** to keep the current entities and remove the source link. Save keeps named prefab definitions and instances in the project manifest. The player resolves the same hierarchy.

In the **Prefabs** dock, choose **Recipes → Signal Display** to set beacon height, name, and marker size. **Preview recipe** shows the result in the viewport. Apply it as a **Linked** prefab or choose **Editable entities** for a detached copy. Select a linked placement and choose **Refresh selected recipe** to update its parameters while keeping local edits. The preview lists any fields it preserves.

In **Prefabs → Packages**, enter `source/marker-kit.zephpackage.json` in the showcase, then choose **Validate package** and **Install package**. Select **Marker Kit Display** under **Recipes** to preview and place it. Packages can include prefab and recipe definitions and use cooked meshes already loaded by the project. Upgrades preserve linked instance overrides and reject incompatible exact dependency pins. Save persists the installed versions in the authoring project. Standalone export keeps the prefab contents and referenced assets.

Choose **Scene → Play** to run a separate copy of the active scene at 60 ticks per second. Pause to step one tick at a time, then stop to return to the edit session. Click the game view to orbit with the arrow keys, zoom with the wheel, or toggle projection with **P**.

Play **Streamed Spatial Audio** to hear the moving chime. **Pause** suspends output, **Step** moves the emitter silently, and **Stop** releases playback. Use **Mute** in the viewport or **Scene → Toggle Play Audio Mute** to change the editor's audio setting.

To keep a position from Play, open **Character and Camera Course**, move the character, and pause. Choose **Apply Positions**, check **Character**, and choose **Apply and Stop**. The dialog shows the local positions before and during Play. Each apply is one undoable edit. Ordinary **Stop** discards gameplay changes.

In **Action Input Workshop**, click the game view to steer with WASD or the arrow keys. Press **R** to reset. Touch dragging steers on touch devices. On Windows, use an XInput controller's directional pad or left stick. Use **Shift+F1** or click another panel to return keyboard focus to the editor. Open **Tools → Input Map** to browse gameplay and menu actions, edit their bindings, or apply an All devices, Keyboard, Gamepad or Touch preset. Stop Play before authoring bindings. Save the project to include its revised bindings in an export.

Open **Character and Camera Course** and start Play. Use WASD or arrows to move, **Space** to jump, **E** near the checkpoint beacon, and **R** to respawn. On Windows XInput, use the left stick or D-pad, right bumper, Y, and X respectively. Orbit with **I J K L**, the right stick, or right-drag. Zoom with **U O**, the left and right triggers, or the scroll wheel. Stop Play to change the keyboard or gamepad bindings under **Tools → Input Map**. **Escape** opens the pause menu. In the standalone player **Shift+Space** controls transport, including when started with `--paused`. In Edit mode, **Inspector → Scene properties → Character** exposes the motor, camera rig, interaction, respawn, and terrain settings.

In **Root Motion Course**, hold a movement key to advance the stride clip. Its planar translation follows the input direction, and the capsule motor handles collisions, grounding, and jumping. **Inspector → Scene properties → Character → Root motion** sets the cooked animation, root joint, playback rate, distance scale, and looping. **Avatar entity** binds the same clip to a child of the character actor. The robot's limbs and vertical motion follow the clip while the capsule controls where it stands. Select a cooked animation in Assets to change the source. Direct control uses `set_character`, and `inspect_play_frame` reports the clip phase and requested movement.

In **Root Turn Workshop**, hold **W** to turn the robot 90° in place and then walk in the new direction. **Extract root yaw** enables this behavior. Press **R** to restore the starting pose.

**Inspector → Scene properties → Character → Movement basis** chooses World, Actor heading or Camera yaw. Actor heading follows the actor's authored orientation and any extracted clip yaw. Camera yaw uses the Play camera's horizontal facing at the start of each fixed tick. Scene default uses World for ordinary movement and Actor heading when root yaw is extracted. Direct control sets or clears the optional `movement_basis` field in `set_character` using `"world"`, `"actor_heading"` or `"camera_yaw"`.

In **Skin Playback Workshop**, select an entity and choose a cooked rig under **Inspector → Visual → Animations**. Set its clip, blend, speed, and looping under **Animation playback**, then select **Apply playback**. Press **F5** to see two arms play different poses from the same asset. Direct control uses `set_entity_property` with a `skinned` visual.

Each arm has its own **Animation markers** in the Visual Inspector. Markers fire on the primary clip and can launch particles from a joint. During Play, **Animation events** lists the recent events by entity. The standalone player reports them through `--animation-events`.

Play **Arcade Target Range** for an instant directional pulse, **Traveling Pulse Range** to watch the pulse cross the arena, or **Top-Down Ability Trial** for an area burst. Move to change the avatar's facing. The default **F** key or gamepad left bumper activates the ability. **R** or gamepad **X** restarts the trial. The HUD follows the project's bindings. **Inspector → Scene properties → Character → Ability trial** exposes the traveling pulse toggle and speed for Ray abilities, as well as range, cooldown, and target settings.

Play **Navigation and Formations** to move six units around a divider. Left-click to select a unit and right-click to move. Hold **Shift** to add to the selection or queue the move. With the viewport focused, the default **Enter** binding selects all units and **R** clears their orders. In Edit mode, **Inspector → Scene → Navigation board** configures the grid, units, obstacles, speed, and formation seed.

In **Lane Battle**, right-click to move the hero and meet the enemy wave in the gap. Press **F** to burst when hostiles are in range and the HUD shows **Ready**. Reach the enemy core and reduce its health to zero. The default gamepad left bumper also casts. Press **R** or gamepad **X** to restart. In Edit mode, the **Lane battle** section of the navigation board configures both teams, their goals, the core, and the hero's ability and resources.

In **Duel Lab**, start Play and click the viewport to focus it. Player one uses **A/D** to move and **F** to strike. Player two uses **J/L** and **K**. **R** restarts the round. The first two Windows XInput controllers also use separate player slots. The blue overlays show hurt boxes, yellow shows push boxes, and red shows strike boxes. Inspect recent commands in **Input → Duel input history**. Stop Play to edit strike frames, damage, and collision boxes under **Inspector → Scene → Duel frame data**.

Open **Runtime UI Workshop** to try the HUD, pause menu, and settings. In Play or the standalone player, use **Pause** or **Escape** to open the menu, then choose **Settings**. Change **UI Scale** or toggle **Control Hints** to preview the HUD. Navigate with the arrows and Enter, a controller, or a pointer. **Apply** keeps the changes and **Cancel** restores the previous values. Standalone Apply saves per-user preferences. Use `--ui-settings PATH` to choose a separate file. Editor Play keeps preferences inside that Play session.

Open **Runtime UI Presets** to try the scrollable scale list. In **Pause → Settings**, scroll or drag the list, or use Up and Down to reveal a preset and Enter to preview it. Right moves focus to **Apply** and Left moves it to **Cancel**. The Runtime UI editor can change the presets and number of visible rows.

Open **Runtime UI Images** to compare **Cutout** and **Alpha Blend** on the same artwork. In the Runtime UI editor, add an **Image** widget, choose a cooked texture, and set its fit and transparency. The standalone package includes the image and its authored settings.

Open **Runtime UI Scroll Panels** and choose **Pause → Settings**. Scroll the mixed-content panel with the wheel, drag its contents or scrollbar, or use Down to focus **Control Hints**. **Apply** and **Cancel** stay in place. In the Runtime UI editor, enable **Scroll vertically** on a panel with a Column layout.

Open **Runtime UI Text Entry** and choose **Pause → Settings**. Click the profile name field or press Enter to edit up to 64 printable ASCII characters. Use Shift with the arrow keys to select text, then choose **Apply** to save the name.

Open **Runtime UI Unicode Labels** to see shaped text, monochrome emoji fallback, and wrapping. The Runtime UI editor offers **Unicode label** and **Wrap text** in scenes configured with the shaped font atlas.

In **Runtime UI Unicode Labels**, choose **Pause → Settings** to edit a Unicode profile name. The single-line field accepts up to 64 UTF-8 bytes and moves, selects, and deletes whole graphemes. Use Ctrl+C, Ctrl+X, and Ctrl+V to copy, cut, and paste in Play or the standalone player. Use Command on macOS. Action replay records the resulting edits so playback works with any clipboard contents.

In that scene, choose **Tools → Runtime UI editor** to edit the widget tree. Pick a widget in the tree or viewport, change its text, layout, or focus links, and choose **Apply widget**. Choose a layer, resolution, and safe area to preview the layout. **Focus guides** shows the resolved navigation links. **Test at preview size** runs the menu from the HUD with those dimensions and insets. **File → Save** stores UI changes in the project manifest. Save As and export carry the edits without changing the source JSON asset.

Open **Imported glTF Signal Arm** and expand **Inspector → Animation markers** to edit clip events. A marker uses a unique positive millisecond time within its clip. During Play, **Animation events** lists recent hits from the primary clip, including its loop number and fixed tick. Direct control uses `set_animation_markers` and `inspect.animation`.

```powershell
cargo run --release --locked -p zeph-player -- --scene gltf-signal-arm --animation-events 180
```

In **Signal Burst Workshop**, enable **Particle burst** on a marker and open **Burst settings** to choose its joint, count, lifetime, speed, size and color. **Apply markers** commits the edit. The burst launches from the joint on the event tick and continues in world space. Play and `--animation-events` report how many particles spawned, remain active, or were dropped at the scene limit.

Open the **Assets** dock to search the project's `source` and `assets` directories, check dependencies, and preview cooked textures. **Import** runs `zeph-cook` in the background. It accepts static glTF or GLB meshes, KTX2 textures, skeletal animation from JSON, glTF or GLB, and 2:1 equirectangular Radiance `.hdr` files. Enter an unused logical ID and point to the cooker executable if it is unavailable beside the editor or on your path.

Choose **HDR Environment** and use an unused `environment/` ID to cook a linear HDR asset. The source can be up to 4096 pixels wide. Cooking bakes directional diffuse lighting and GGX-filtered reflections from a sky up to 512 pixels wide. Open **Imported HDR Environment** in the Showcase and use **Inspector → Environment → Apply HDR settings** to switch between a cooked map and the built-in presets. Direct control uses `set_entity_hdr` with an `environment_map` asset ID. Re-cook the original `.hdr` to upgrade an older map.

After a mesh import finishes, select one or more entities and open **Inspector → Visual**. Use **Search cooked meshes** to find the new asset by its ID. Direct control can assign the same ID with a Visual `set_entity_property` edit. Undo restores the previous visuals. The cooked asset stays available for other entities, and a checked export includes it when the saved project references it.

Select an asset in **Assets** and choose **Move or rename…**. Enter an unused path under `assets/` with the same extension. Cooked assets, WAV, Luau, Wasm, and runtime UI JSON keep their logical IDs. The move takes effect immediately and leaves the scene revision unchanged. For WAV, Luau, Wasm, and runtime UI JSON, use the editor to move the file and share `assets/.zeph-runtime-locations.json` with the project. Cooked files carry their own IDs and can also be moved outside the editor. When a cooked file is absent from its standard path, Zeph3D looks for a unique file with the same ID. Export writes assets to their standard paths.

Open **View → Profiler** to capture the visible viewport. Drag the dock divider for more room. CPU viewport update time includes scene extraction, preparation and submission. GPU viewport time covers the encoded viewport commands. These scopes exclude egui composition, presentation and input latency. The panel shows pass order, submitted work and cached textures. **Collider view** switches supported physics scenes to outlines. Capture pauses when the Profiler or viewport is hidden, and the Console keeps a bounded message history.

Use **Scene → Run Current Scene** (**Shift+F6**) or **Run Specific Scene** (**Ctrl+Shift+F5**) to launch the project in the standalone player beside the editor. Save pending changes when prompted. Use **Stop Standalone Player** to end that session.

Open **File → Export project…** to validate or export the current committed revision, including unsaved edits. Choose a player executable and an unused output directory whose parent exists. The **Standalone** profile checks the project and its runtime assets. The **Checked** profile also runs the packaged player's project check before installation. The Export dock reports progress and records the last successful package. Use **Run** to launch that package.

To update an existing package, enable **Replace existing package** in the Export dock. The packer CLI also accepts `--replace`. The output volume must support atomic directory exchange. The receipt shows the folder holding the complete previous package.

On WSL, choose an output folder on the Linux filesystem so atomic installation is available.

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

### Control the editor from a script

Run `zeph-editor --control-stdio projects/showcase` for a windowless session, or launch the editor with `--control-live` to control a visible session. Send one JSON object per line on stdin and read its response from stdout. Each request carries a version and an ID. The response echoes the ID and contains a `result` or `error`.

Use `{"kind":"set_motion_vectors","enabled":true}` to toggle the motion diagnostic. `inspect` reports `viewport.motion_vectors_requested` and the live `viewport.motion_vectors` sample when available. Indexed HDR scenes report `indexed_candidates` and `indexed_template_indices` in the sample.

Use `{"kind":"set_anti_aliasing","mode":"taa"}` to select Temporal AA. The live `viewport.temporal_aa_samples` reports the accumulated sequence length when supported. Select `off`, `fxaa`, or `msaa4x` to resume the usual viewport mode.

Set **Viewport resolution** in **Editor Preferences** to Adaptive to reduce render size in smaller docks. The same workspace setting is available through `{"kind":"set_viewport_resolution","mode":"adaptive"}` or `"mode":"fixed"`. In `inspect`, `viewport.width` and `viewport.height` are the coordinate bounds for input. `viewport.render_width` and `viewport.render_height` report the texture size once the live viewport exists.

Use `{"kind":"set_ascii_view","enabled":true,"source":"depth"}` to show depth glyphs. Omit `source` to use color. `inspect` reports `viewport.ascii_view` and `viewport.ascii_source`.

Use `{"kind":"preview_demo_conversion","scene":"hierarchy","tick":30}` to review a proposed conversion. Apply it through `invoke` with action `convert_demo_geometry` and edit `{"command":"convert_demo_geometry","scene":"hierarchy","tick":30}`. The same edit works in a `zeph-edit apply` command array.

Use `inspect_recipe_packages` for installed versions and `preview_recipe_package` with a `package` object to validate one manifest. `preview_recipe_package_file` accepts a `path` relative to the project. Invoke `install_recipe_package` with the typed `{"command":"install_recipe_package","package":…}` edit to install or upgrade one package. For a coordinated upgrade, `preview_recipe_package_files` and `install_recipe_package_files` take a `paths` array. Use `preview_recipe_packages` with a `packages` array or invoke `install_recipe_packages` with the matching edit to submit manifests directly. `zeph-edit apply` accepts both edit forms and can open a project directory or a saved manifest.

On HDR scenes, invoke `set_ambient_occlusion` with a `scene` and an `ambient_occlusion` object containing `enabled`, `radius` and `intensity`. Use null to remove the settings. Send `set_lighting_preview` with `view` set to `ambient_occlusion` or `linear_depth` and an `enabled` flag to toggle diagnostics.

Invoke `set_height_fog` with a `scene` and `height_fog` settings containing `enabled`, `color`, `density`, `base_height` and `half_height`, or null to remove them. Use `set_fog_preview` to toggle the fog-factor diagnostic.

Invoke `set_shadow_cascades` with a `scene` and `shadow_cascades` settings containing `enabled`, `split_depth`, `blend_width` and `far_depth`, or null to restore the single shadow map. Pass `shadow_cascades` or `shadow` to `set_lighting_preview` for the diagnostic views.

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

Use `{"kind":"inspect_play_audio"}` to read the live audio state, applied emitter position, and device frame count. While `pending` is true, the last applied sample may precede the requested transport change. Send `{"kind":"set_play_audio_muted","muted":true}` to mute Play audio. Windowless editor control opens no audio device.

While paused, send `{"kind":"inspect_play_positions"}` to review changed local positions by entity ID. Pass the returned `sample` and the desired entity IDs in `{"kind":"apply_play_positions","sample":"SAMPLE","entities":["actor"]}`. A stale sample requires a fresh inspection. Successful apply returns to Edit.

Use `activate_panel` with `panel:"input"` to show the input dock. `inspect_game_input` returns the project map, pending actions and the previous fixed tick. Send `game_input` with an `event` such as `{"type":"button","device":{"kind":"keyboard","id":200},"control":{"keyboard":"d"},"pressed":true}`. Use `set_input_map` through the action registry to change the project map. The `apply_input_preset` command accepts `all_devices`, `keyboard`, `gamepad` or `touch` in its `preset` field. The standalone player accepts `--scene input-workshop --input-replay TRACE.json` with a `ticks` count and an ordered `events` array of `{tick,event}` entries. Add `--capture FILE.png` to render the resulting pose.

Add `--record-action-replay ACTIONS.json` when running a physical input trace to save its resolved action frames. Play the recording with `--input-replay ACTIONS.json` in the same scene. The recording uses the original action values after bindings change and retains ordered navigation commands.

To record directly in the editor, select an action-input scene and open **Tools → Input Map → Record Play**. Stop Play, enter a new filename in the Input dock, then select **Save replay**. The player opens it with the same `--input-replay` option. Direct control uses `play` with `operation:"start_recording"`, followed by `save_play_recording` after Stop.

To record a standalone run, launch an action-input scene with `--scene character-course --record-action-replay ACTIONS.json` and close its window normally to save. Launch the same scene with `--input-replay ACTIONS.json` to replay it.

For `character-course`, `inspect_play_frame` includes the actor, ground, camera, and checkpoint state. The same replay format drives the standalone player, which prints a `Character` snapshot. Invoke `set_character` with a scene ID and the desired `character` settings from `inspect` to edit the authored configuration.

For ability trials, `inspect_play_frame` and the standalone `Character` snapshot include target health, cooldown, result, and restart count. Set the trial's `delivery` to `{"kind":"projectile","speed":9.0}` through `set_character` to make a Ray ability travel. The snapshot reports active positions under `projectiles` and the latest termination tick under `last_impact_tick`. Use `set_input_map` to edit the `ability` and `reset` actions.

For `navigation-course`, invoke `set_navigation` with the scene ID and the desired `navigation` settings from `inspect`. During Play, send `navigation_order` with a `command` such as `{"type":"select_all"}` or `{"type":"move","destination":{"x":12,"z":7},"queued":false}`. The command also accepts `select` by authored IDs, `cancel`, and `set_unit_enabled`. Use `navigation_pointer` with a render-pixel `position` and an `intent` of `{"type":"select","additive":false}` or `{"type":"move","queued":false}`. The `navigation` snapshot in `inspect_play_frame` lists units, routes, selection, and rejected moves. For standalone replay, include the board's authored `seed` and wrap each typed order as `{"tick":0,"event":{"navigation":{"type":"select_all"}}}`. The player prints the final `Navigation` snapshot.

**Crowd Navigation Passing Bay** demonstrates exclusive cells and passing on flat or baked RTS boards. In Play, send the west unit toward the east unit's cell `(7, 1)`, then send the east unit toward `(1, 1)`. The first unit backs into the bay so the opposing unit can pass. Toggle the feature under **Inspector → Navigation board → Crowd avoidance** or set `crowd_avoidance` through `set_navigation`. The Play snapshot reports whether units are waiting and which cells they reserved.

For `lane-battle`, use the same commands to author the nested `navigation.lane` settings and move the hero. Send `game_input` for the bound ability and restart actions. Replay files can mix those input events with typed navigation orders. The `navigation.lane` snapshot includes hero health, energy, cooldown, objective health, wave count, result, and each unit's gameplay visibility. Combat controls wave-unit selection eligibility and lifetimes.

**Lane Battle with Crowd Avoidance** enables the same **Crowd avoidance** setting for lane waves. A claimed spawn cell defers its unit until a later wave. Move the hero into an incoming spawn lane to see a unit wait, then clear the cell. The Play snapshot reports deferred spawns with the lane state.

For `duel-lab`, `set_duel` applies the scene's authored `duel` settings from `inspect`. Send `game_input` using keyboard device IDs 0 and 1 for the two seats. `inspect_play_frame` returns the combat snapshot, a BLAKE3 hash, and current collision boxes under `duel`. Pause Play before passing a matching snapshot to `restore_duel`. The standalone `--input-replay` path prints the same `Duel` report after the last tick.

Use `inspect_runtime_ui` to read the scene's UI document, active layer, focus, bounds, and scale settings. Send `runtime_ui` with a `command` such as `{"operation":"navigate","direction":"down"}`. The control also accepts `pause`, `back`, `activate`, `set_scale` with a `value`, and `pointer` with `id`, `phase`, and render-pixel `position`. Send `game_input` to drive the same menu through the project's action map. Runtime UI documents are versioned JSON assets under `assets/ui` and travel with a standalone export.

Use `inspect_ui_authoring` to read the effective UI document, editor selection, clipped bounds, and directional focus links. Use `select_ui_widget` with a `selection` containing the `document` asset ID and `widget` ID, or use `pick_ui_widget` with a render-pixel `position`. Set the preview through `set_ui_preview` with `settings` containing `width`, `height`, `insets` in left/top/right/bottom order, and `layer`. Enable overlays through `set_ui_focus_guides`, or invoke `test_runtime_ui` to run a menu test at the chosen dimensions. Invoke the `edit_runtime_ui` action with a typed edit. For example, `{"command":"edit_runtime_ui","document":"ui/workshop","operation":{"operation":"set_text","widget":24,"text":"KEEP SCALE"}}`.
The Assets dock refreshes automatically after filesystem changes under `source/` and `assets/`. **Refresh** starts a scan on demand. Use `inspect_assets` with optional `offset` and `limit` to query the index, job status, watcher state, and `scan_generation`. Use `filter_assets` with `query` and optional `asset_kind`, `select_asset` with a project-relative `path`, and `refresh_assets` to rescan. Send `import_asset` with `request` containing `kind`, `source`, `id`, and optional absolute `cooker` path. Use `cancel_asset_job` to cancel the active worker job.

Send `move_asset` with a `request` containing the asset `id` and a project-relative `destination`. Use forward slashes. Wait for the `moved` outcome and a null `job` in `inspect_assets` before using the refreshed index. If `move_warning` is present, the location change succeeded and the old path needs attention.

Use `inspect_extensions` to get activation status and contribution IDs, and `set_extension_enabled` with an `owner` and `enabled` to change them. Registered actions run through `invoke`. Send `set_extension_property` with a `contribution` and a numeric `value` to edit the active matching entity. Send `import_extension_asset` with a `contribution` and the same `request` shape as `import_asset`. `inspect_preferences` and `reset_preferences` operate on the workspace settings. Use `activate_panel` with `preferences` or `extension_tools` to open the corresponding dock.

Use `activate_panel` with `panel:"profiler"` in the visible editor. `inspect_profiler` returns timings, submission counters, resources and recent messages. Pass `limit` to bound the returned rows. `set_profiler_capture` and `set_collider_view` take `enabled`. `clear_profiler_samples` resets the sample history. GPU timing values are null until a supported query completes.

Invoke `set_physics_hinges` with `scene` and `joints` to replace the list shown under `inspect.scene.geometry.joints`. Each hinge uses two zero-based `bodies` indices and two `local_anchors` as XYZ triples. Set Z to zero in 2D. In 3D, optional `local_axes` are normalized and default to +Z on both bodies. The same edit works in a `zeph-edit apply` command array.

`set_physics_collider` takes `scene`, a zero-based `body` index, and a `collider` object. Capsules and cylinders use `type`, `half_height`, and `radius`. A 2D box edit takes XYZ `half_extents` with zero Z. Its saved scene definition uses XY extents. The command also works with `zeph-edit apply`.

`set_physics_constraints` replaces `inspect.scene.geometry.constraints` for the supplied `scene`. Each joint takes two zero-based `bodies` indices, two XYZ `local_anchors`, optional `local_euler_degrees`, and a `motion` object with `type` set to `fixed` or `slider`. A slider accepts optional `limits` along the first frame's local X axis. In 2D use XY anchors and Z rotation. The same edit works with `zeph-edit apply`.

For GPU-culled draws, **GPU frustum survivors** shows how many candidates passed the camera frustum test. `inspect_profiler` returns the count in each frame's `submission.gpu_visible_instances`. The field is `null` when the count is pending, skipped, or unavailable, and `0` when the GPU culled every candidate.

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

## Cook a static mesh

The cooker accepts static triangle meshes from glTF or GLB and writes a `.zasset` containing geometry, bounds, and source fingerprints. Open **Imported glTF Materials** in the showcase to see a panel with textured enamel, a cutout grille, and blended glass. The cooker preserves primitive material assignments and embeds mipmapped KTX2 textures for base color, metallic/roughness, normals, occlusion, and emissive. It accepts PNG and JPEG images from relative files, data URIs, and GLB buffer views. Each map can select its own TEXCOORD set.

Open **glTF Texture Samplers** and use **Step** or **Play** to rotate the panel. The top row compares clamp, repeat, and mirrored repeat. The bottom row compares base-level nearest sampling, linear sampling within one mip level, and trilinear filtering. Each texture binding preserves its glTF wrap and filter settings, even when several bindings share an image. Older cooked meshes and authored materials keep nearest filtering with clamp addressing.

Open **glTF Surface Sidedness** for front and back views of single- and double-sided materials, including mirrored nodes and entities. Viewport picking skips hidden backs. Double-sided back faces reverse their shading normals. Negative scale values in the Inspector mirror an entity, and the gizmo preserves their signs. Earlier cooked meshes and explicit authored material overrides retain two-sided rendering.

Open **glTF Material UV Sets** to compare shared coordinates at upper left with per-map coordinates at upper right. The lower tiles show masked and blended materials. Normal mapping uses the normal texture's own coordinates to orient the tangent basis.

Open **HDR Textured Materials** to see that panel under warm and cool lights with cascaded shadows, ambient occlusion, and bloom. Cutouts cast patterned shadows, and blended surfaces composite in linear HDR before tone mapping. Edit the lights in **Inspector → Local lights**.

Put a mesh and its external files under the project's `source` directory, then use **Assets → Import** with an unused `mesh/` ID. Select the result under **Inspector → Visual** and choose **Cooked material** to use the imported surfaces. Checked export includes the mesh with its textures. The Assets dock reports when a tracked external image changes.

Static mesh imports share identical cooked textures under `assets/texture/gltf`. To use the same layout from the CLI, pass `--shared-textures <project>/assets`. The source files stay in place, and the CLI still supports a self-contained mesh when the option is omitted.

Enable **Generate mesh LODs** when importing a static mesh to cook up to three simplified levels. The editor and player select a level for authored meshes from estimated screen-space error. Open **Static Mesh Detail Levels** in the Showcase, select a panel, then zoom the viewport to see its active LOD and triangle count. Direct control uses `import_asset` with `mesh_lods: true` and reads `inspect.viewport.mesh_lods`.

Open **Indexed Mesh Detail Levels** to see the same asset instanced across a grid. A `mesh_visibility` scene enables per-instance detail selection with `"lods": true`. Direct control reports the visible tier counts and estimated camera triangles in `inspect.viewport.indexed_lods`.

```powershell
zeph-cook mesh model.gltf mesh/model model.zasset --lods
```

```sh
cargo run --locked -p zeph-cook -- mesh projects/showcase/source/beacon.gltf mesh/beacon projects/showcase/assets/mesh/beacon.zasset
cargo run --locked -p zeph-player -- --scene beacon
cargo run --locked -p zeph-player -- --scene imported-gltf-materials
```

## Projected decals

Open **Projected Decals** in the Showcase to see a stencil on terrain, a bulkhead and a curved mesh. To place your own, add an entity and choose **Inspector → Add Component → Projected Decal**. Assign a cooked sRGB texture. The entity's local X and Y scale set the footprint, and its Z scale sets the depth along local −Z. Rotate the entity to aim the projector. Decals clip to opaque terrain, cubes and cooked static meshes and respect the scene depth.

Direct control uses `set_entity_property` with `component_presence` or `component_fields` for `zeph/projected-decal`. Viewport inspection reports the active projectors and clipped triangle count in `viewport.projected_decals`.

## Cook a texture

With the Khronos `ktx` command on `PATH`, cook a PNG into a mipmapped Basis UASTC asset. Use `--ktx <executable>` to select a tool explicitly or pass an existing supported KTX2 file as the source. PNGs default to sRGB. Use `--linear` for linear data.

```sh
cargo run --locked -p zeph-cook -- texture projects/showcase/source/checker.png texture/checker projects/showcase/assets/texture/checker.zasset
cargo run --locked -p zeph-player -- --scene checker
```

The player selects BC7 on compatible devices with block-aligned Basis assets and falls back to RGBA8. Pass `--texture-rgba8` to exercise the fallback on a device with BC7 support.

## Cook a skeletal animation

Open **Imported glTF Signal Arm** in the showcase to try its two named clips. In **Inspector → Animation playback**, choose a clip, optional blend target and weight, speed and looping. Apply the settings and choose **Preview in Play**. Save the project to include those settings in the standalone player.

To use your own rig, put the glTF or GLB and any external buffer files in the project's `source` directory. Open **Assets → Import**, choose **Animation**, and enter an `anim/` ID. Select the cooked asset and choose **Create skinned scene**. Direct editor control exposes `create_skinned_scene`, `set_animation_playback`, and the selected scene's `animation` details in `inspect`.

The importer supports one skinned triangle mesh with four influences per vertex and linear translation, rotation, and scale channels. **Textured Signal Arm** demonstrates independent material UVs, normal maps that follow the pose, a cutout grille, and overlapping translucent panes. **HDR Signal Arm** uses the same rig with lights, shadows, and bloom. Enable it on a skinned scene with **Inspector → Scene → HDR lighting**. Playback deforms the skin at fixed ticks. Animation-driven gameplay motion and events require separate authoring.

```sh
cargo run --locked -p zeph-cook -- anim projects/showcase/source/gltf-signal-arm.gltf anim/gltf-signal-arm target/gltf-signal-arm.zasset
cargo run --locked -p zeph-player -- --scene gltf-signal-arm
```

The original **Skinned Signal Arm** scene uses the version 1 JSON rig and two blended clips.

## Author particles

Open **Particle Foundry** in the showcase and select **Ember particles** or **Plasma particles** in the Hierarchy. Use **Inspector → Particle emitter** to change the seed, birth rate, lifetime, motion, size and color. Choose **Apply emitter** and **Preview in Play**. Save the project to include the settings in a standalone package.

Open **HDR Composition Workshop** and start Play to see particles blend through glass under fog and bloom. Click **Pause** inside the HUD to open runtime settings. The HUD retains its display colors when you adjust the scene's HDR profile.

Select an entity and choose **Attach particle emitter** to use the same component in another scene. Motion follows the entity's local axes. Particle size is measured in world units. The seed reproduces the same particles at the same fixed tick. Direct control provides `set_particle_emitter`, `inspect.particle_emitter` and `inspect_play_frame.particles`.

## Sculpt terrain

Open **Terrain Survey** in the showcase and enable **Terrain brush** in the viewport toolbar. Click the surface to raise it. Set a negative **Amount** under **Inspector → Scene → Terrain** to lower it. Each click is one undoable stroke. Press **Escape** to exit the brush, then enter **Play** and use **WASD** to walk the edited surface.

Use **Add terrain** in the Terrain Inspector to create a height grid in an entity scene. The Inspector edits its origin, cell size, dimensions, colors and individual sample heights. Width and depth count sample points, with up to 25 per axis within the scene's vertex budget. The project saves heights in X order within each row, advancing along Z. Scenes with a Character component build collision from the saved terrain triangles when Play starts or the standalone scene loads.

Direct control provides the `set_terrain` and `sculpt_terrain` edit actions, the `set_terrain_brush` tool settings, and `terrain_height` and `terrain_hit` queries.

## Bake terrain navigation

Open **Baked Terrain Navigation** in the showcase. In Edit mode, expand **Inspector → Scene → Navigation board** to see walkable and blocked cells. The bake uses terrain slope and the footprints of the board's assigned cube obstacles. After editing the terrain, an obstacle footprint, or the bake settings, choose **Rebuild navigation** before Play or export.

In Play, left-click **Trail Agent** and right-click the ground near the beacon across the divider. **Ctrl + right-click** toggles a temporary blocker. A blocker on a remaining route cancels that order. Issue a new move to route around it. Stopping Play clears temporary blockers.

Direct control provides the `bake_navigation` action and the `inspect_navigation_bake` query. During Play, send `navigation_order` with `{"type":"set_cell_blocked","cell":{"x":7,"z":13},"blocked":true}` or pass `{"type":"toggle_blocker"}` as the `navigation_pointer` intent.

## Inspect cooked mesh visibility

Open **Cooked Mesh Visibility** in the showcase and orbit the viewport. The scene uses 16,384 instances of the cooked Beacon mesh. The **Profiler** shows the candidate count, frustum pass and indexed draw on GPU-capable wgpu adapters. Native Vulkan and the wgpu fallback cull on the CPU and draw the surviving instances with the same indices. The standalone scene orbits automatically.

Open **Indexed HDR Workshop** for the cooked material panel under cascaded and local shadows, ambient occlusion and bloom. In the Scene Inspector, enable **Use cooked materials** on an indexed mesh scene to make **HDR lighting** available. The same edit is available through `set_entity_hdr`. Opaque and cutout ranges cast shadows. The Profiler shows the visibility and lighting passes and the total caster submissions across shadow tiles.

Open **Indexed Glass Workshop** and orbit to see the cyan and amber layers change order around the opaque rail and cutout trim. Cooked blended primitives sort back to front across visible instances in both the standard and HDR paths. The Profiler reports the sorted draw runs and submitted blend instances.

Open **Crossing Glass Workshop** to compare transparency on intersecting panes. Use **Inspector → Scene → Indexed transparency** to switch between surface sorting and weighted blending. Weighted mode estimates the visible layer colors per pixel and keeps opaque and cutout depth in both AA modes. If the attachments are unsupported, the renderer uses sorted blending. The Profiler shows the effective mode and weighted attachment size. Direct editor control exposes `set_visibility_transparency`.

## Edit the hierarchy

Select a row in **Hierarchy** and press **F2** to rename it in place. The row’s context menu also offers **Rename**. Press **Enter** to apply or **Escape** to cancel. Drag a row onto its new parent, or onto the **Entities** heading to make it a root. A normal drop preserves its world pose. Hold **Alt** at release to keep its local transform. The hierarchy displays a reason when a drop is rejected. Both edits use the same Undo history as `rename_entity` and `reparent_entity` in direct editor control.

The `reparent_entity` command accepts `"mode": "keep_world"` or `"mode": "keep_local"`. Omitting `mode` keeps the legacy command behavior of preserving local values.

## Package and benchmark on Windows

```powershell
cargo build --locked --release -p zeph-player
cargo run --locked -p zeph-pack -- target/release/zeph-player.exe projects/showcase target/showcase-player
cargo run --locked --release -p zeph-bench -- scene --player "$PWD/target/release/zeph-player.exe" --project projects/showcase --scene beacon --backend vulkan --warmup 30 --frames 120 --output target/beacon-run.json
```

The package places the player beside its project and cooked assets so it can run from any working directory. Benchmark receipts include warmup-excluded samples, percentiles, input fingerprints, and machine information. CPU wall time includes GPU waits. GPU timestamps cover the draw pass.

For a headless buffer upload benchmark, use the same size, warmup and sample count for each backend. The receipt separates host writes from copy submission and completion. A byte-for-byte readback checks the transferred data before and after timing.

```sh
cargo run --locked --release -p zeph-bench --features buffer-bench -- buffers --backend vulkan --bytes 1048576 --warmup 120 --samples 1000 --output target/ash-upload.json
cargo run --locked --release -p zeph-bench --features buffer-bench -- buffers --backend wgpu --bytes 1048576 --warmup 120 --samples 1000 --output target/wgpu-upload.json
```

The headless texture benchmark uses the same RGBA8 mip data on native Vulkan and wgpu. Use `--strategy batch` to complete a full upload set together or `--strategy single` to wait after each texture. The receipt includes completed upload times and the number of GPU mip probes verified.

```sh
cargo run --locked --release -p zeph-bench --features texture-bench -- textures --backend vulkan --width 257 --height 129 --textures 16 --strategy batch --output target/ash-textures.json
```

## Compile Slang shaders

Set `SLANGC` to your `slangc` executable to build the native Vulkan color and texture pipelines from Slang. Ordinary builds compile the shared WGSL with Naga for Vulkan. The wgpu renderer uses WGSL.

`zeph-shaderc` compiles the entries in a shader manifest to SPIR-V, checks the reflected descriptor layout, and writes Rust binding metadata.

```powershell
cargo run --locked -p zeph-shaderc -- crates/zeph-rhi/src/texture.shader.json target/textured-shader
```

## Development checks

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

The workspace disables incremental compilation and omits Rust debug info from development builds and tests by default. To include debug info for a debugger, set `CARGO_PROFILE_DEV_DEBUG=1` for the build.
