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

## Add a showcase scene

The player loads `projects/showcase/project.json` from disk. Add a scene with a unique ID, a title, a linear RGB background, and a geometry configuration. The existing entries show the version 1 schema. Pair each new visible engine feature with a showcase scene or interaction so it can be exercised from the player.

```sh
cargo run --locked -p zeph-player -- --list-scenes
cargo run --locked -p zeph-player -- --scene triangle
cargo run --locked -p zeph-player -- --project projects/showcase --scene cube --frames 120 --gpu-timing
```

`--frames` advances animation at fixed 1/60-second steps and exits after the requested number of presentations. `--gpu-timing` uses GPU timestamps and waits for readback. `--validation` enables graphics API diagnostics. Native Vulkan validation needs `VK_LAYER_KHRONOS_validation` from the Vulkan SDK or a portable layer installation.

The `hybrid` scene starts at an isometric angle with a cooked mesh and camera-facing sprites in the same world. Press **I** to switch projection, and click an object to select it.

The `physics-2d` and `physics-3d` scenes run rigid bodies through the fixed update. Press **D** to show collider outlines and **R** to replay the scene from its initial state.

The `spatial-audio` scene streams a chime from the gold emitter as it moves past the cyan listener. Use `--mute` for silent interactive playback.

The `gameplay-reload` scene moves an ECS actor on each fixed tick. The regular player and standalone exports use statically linked Rust gameplay.

The `hdr-lighting` scene lights the cooked beacon and two material spheres with a moving sun and an environment map. **L** cycles lighting and debug views, **E** switches the environment, and **[** and **]** adjust exposure.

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

Pass `--aa msaa4x` to smooth geometry edges in the player, captures or scene benchmarks. The default is `--aa off`. When the required render formats lack four-sample support, the player reports the fallback and benchmarks reject the mismatch.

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
cargo run --locked -p zeph-editor -- projects/showcase
cargo run --locked -p zeph-edit -- inspect projects/showcase signal-arm
```

The editor previews the same scenes as the player. Select a scene, step its simulation, edit the scene title, background or camera, and use Undo or Redo. **Save copy** writes a new manifest. The CLI accepts the same semantic commands as a JSON array with `zeph-edit apply PROJECT COMMANDS.json --output MANIFEST.json`.

Drag a dock tab or divider to rearrange the workspace. The **Panels** menu reopens closed panels and restores the default layout. **Focus viewport** temporarily fills the workspace with the scene. The editor saves layout preferences beside the project in `.zeph-editor-layout.json`.

The viewport's **AA Off** menu enables **MSAA 4×** without restarting the current scene.

Open **Editable Entity Workshop** to create and select entities in a hierarchy. The entity inspector edits local position, XYZ rotation in degrees, scale, parent and visual. Use a cube, a mesh referenced by the project, or an empty grouping entity. Reparenting keeps the local transform. Move an entity's children before deleting it.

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

## Cook a static mesh

The cooker accepts opaque triangle meshes from glTF or GLB and writes a versioned `.zasset` containing vertices, indices, bounds, and source fingerprints. The player resolves asset IDs from the project's `assets` directory. The showcase includes a cooked copy of its beacon.

```sh
cargo run --locked -p zeph-cook -- mesh projects/showcase/source/beacon.gltf mesh/beacon projects/showcase/assets/mesh/beacon.zasset
cargo run --locked -p zeph-player -- --scene beacon
```

## Cook a texture

With the Khronos `ktx` command on `PATH`, cook a PNG into a mipmapped Basis UASTC asset. Use `--ktx <executable>` to select a tool explicitly or pass an existing supported KTX2 file as the source. PNGs default to sRGB. Use `--linear` for linear data.

```sh
cargo run --locked -p zeph-cook -- texture projects/showcase/source/checker.png texture/checker projects/showcase/assets/texture/checker.zasset
cargo run --locked -p zeph-player -- --scene checker
```

The player selects BC7 on compatible devices with block-aligned Basis assets and falls back to RGBA8. Pass `--texture-rgba8` to exercise the fallback on a device with BC7 support.

## Cook a skeletal animation

The signal arm scene uses a cooked skeleton and skin with two blended clips. The source JSON contains indexed geometry, joint weights, rest transforms and keyed translation, rotation and scale.

```sh
cargo run --locked -p zeph-cook -- anim projects/showcase/source/signal-arm.json anim/signal-arm projects/showcase/assets/anim/signal-arm.zasset
cargo run --locked -p zeph-player -- --scene signal-arm
```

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

The workspace disables incremental compilation in `.cargo/config.toml`.
