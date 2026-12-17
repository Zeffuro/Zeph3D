# Zeph3D browser player spike

Signal Crossing is one authored Zeph3D scene exported to a browser player. The renderer uses wgpu’s WebGPU backend and reports the requested features and limits before creating a device. The guest is a separate Rust WebAssembly module with a bounded memory and no host imports. Reach the gold gate, then use Restart. The player saves the finish count in browser storage when possible. A count marked **this session only** stays available through Restart. A reload reads the last saved count.

The export accepts one perspective scene with static cube entities and two named markers for spawn and goal. The browser profile provides tints, checker texels, movement bounds and the goal radius. The exporter rejects scene features outside that subset. The exported player uses its own small runtime and UI.

The separate [Luau host probe](luau-probe/README.md) exercises the engine's interpreted host and runtime limits in a browser.

Tabs on the same origin share a finish count. Each save adds only the finishes still unsaved in that tab. With Web Locks, tabs take turns updating the count. You can restart while a save waits. Wait for **(saving)** to disappear before closing or reloading. Without Web Locks, simultaneous saves can still race. A failed write keeps the unsaved finishes in that tab for the next attempt. An unreadable or unfamiliar record stays intact.

## Build and run

Use the repository Rust toolchain with the `wasm32-unknown-unknown` target, Python 3, and [wasm-bindgen CLI 0.2.126](https://github.com/wasm-bindgen/wasm-bindgen/releases/tag/0.2.126). Run these commands from the repository root with a reusable build-cache path and the path to your wasm-bindgen executable.

```powershell
python -B experiments/browser-player/build.py ./target/signal-crossing-web --target-dir $browserCache --bindgen $wasmBindgen
python -B experiments/browser-player/serve.py ./target/signal-crossing-web
```

The build requires the locked dependencies in the local Cargo cache and an unused package output directory. Open the loopback address that the server prints. Use W A S D or the arrow keys to move, and drag to look. Capture pointer is optional. Press Escape to release it.

For HTTPS loopback testing, pass `--cert` and `--key` to the server. A deployed copy needs an HTTPS origin and `application/wasm` for `.wasm` files. Serve `manifest.json` without caching and cache versioned payloads by their package ID. The player verifies the manifest and loaded payload hashes. Its Wasm modules use ordinary single-threaded memory.

## Local checks

```powershell
python -B -m unittest discover -s experiments/browser-player -p test_export_scene.py -v
node experiments/browser-player/test_guest.cjs ./target/signal-crossing-web/guest.wasm
cargo clippy --manifest-path experiments/browser-player/Cargo.toml --locked --offline --target wasm32-unknown-unknown --all-targets -- -D warnings
```

With the local server running, `playwright-core` available to Node and a WebGPU-capable Chrome installation, run `node experiments/browser-player/test_pointer.cjs`. For Edge, run `node experiments/browser-player/test_pointer.cjs http://127.0.0.1:8765/ msedge`. The test uses a fresh headless browser, checks capture retry and destroys the game's WebGPU device during pointer lock and drag to verify that the browser releases the pointer.

If the graphics device disconnects after the game loads, choose Restore graphics. The player redraws the current view and keeps any unsaved finishes in this tab. If the device is still unavailable, you can retry. Press movement keys again or recapture the pointer to resume.

Run `node experiments/browser-player/test_recovery.cjs` with the same server and browser options to check a refused retry, restoring mid-walk and saving a queued finish once after recovery.

Run `node experiments/browser-player/test_audio.cjs` with the same server and browser options to check audio recovery. If sound stops during play, choose Enable sound. You can still hear a missed finish cue until you restart or reload.

Run `node experiments/browser-player/test_frames.cjs` to check the gate and floor in screenshots of Signal Crossing at spawn and finish. When Restart receives keyboard focus, the player must already report the final position and draw. The browser can display the submitted image later. The test allows up to two seconds for each view to appear, then checks that idle images stay unchanged without further GPU submissions. Restart and reload must restore the original spawn image.

The player keeps the first 400 animation intervals in `window.zephProbe.intervals`. For the full page session, `window.zephProbe.activeIntervals` reports the number of positive intervals, the longest in milliseconds, the 16.7 ms test budget and the count above that budget. These measure animation callbacks during visible gameplay. Time spent reading the instructions, waiting to restart or returning from a hidden tab is excluded. Restart continues the totals and reload clears them.

Run `node experiments/browser-player/test_pacing.cjs` with the same server and browser options to check two delayed callbacks after the first 400 intervals. The test controls callback timestamps, so use a separate run with normal browser timing for performance measurements.

Run `node experiments/browser-player/test_storage.cjs` with the same server and browser options to check two tabs, queued saves, quota recovery, clearing progress and preservation of incompatible records. The test fills storage only in a fresh browser context.
