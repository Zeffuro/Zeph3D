# Verification and builds

Validate the Showcase, capture scenes, compare timings and check packages. Run the commands from the workspace root.

[Documentation](README.md) · [Zeph3D](../README.md)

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

In Showcase, play **Meridian | Sunlit Passage** or **Meridian | Lantern Passage** to travel through the gallery. For a matched pair of captures, use `--scene passage-day` and `--scene passage-night` with `--camera-path projects/showcase/cameras/meridian-passage.json` and separate output directories. Ticks 0, 120, 180, 240 and 330 correspond to the five saved views from Approach to Meridian.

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

Set `SLANGC` to your `slangc` executable to build the native Vulkan vertex-color, scalar PBR, cutout sprite and blended sprite pipelines from Slang. Ordinary builds compile the shared WGSL with Naga for Vulkan. The wgpu renderer uses WGSL.

`zeph-shaderc` compiles the entries in a shader manifest to SPIR-V, checks the reflected descriptor layout, and writes Rust binding metadata. The texture manifest covers both the cutout and blended vertex and fragment entry points.

```powershell
cargo run --locked -p zeph-shaderc -- crates/zeph-rhi/shaders/geometry/texture.shader.json target/textured-shader
```

## Development checks

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

The workspace disables incremental compilation and omits Rust debug info from development builds and tests by default. To include debug info for a debugger, set `CARGO_PROFILE_DEV_DEBUG=1` for the build.

## Preview documentation locally

For work on the documentation itself, install [mdBook](https://rust-lang.github.io/mdBook/guide/installation.html) (0.5.4) and Python 3. Run these commands from the repository root.

```sh
python docs-support/build.py
python -m http.server 8765 --bind 127.0.0.1 --directory target/doc
```

Open [the local manual](http://127.0.0.1:8765/manual/) to preview the guides, search index, and generated Rust API. After generating the Rust API, use `mdbook build` to rebuild only the guides.
