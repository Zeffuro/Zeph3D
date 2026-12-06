# Zeph3D browser player spike

Signal Crossing is one authored Zeph3D scene exported to a browser player. The renderer uses wgpu’s WebGPU backend and reports the requested features and limits before creating a device. The guest is a separate Rust WebAssembly module with a bounded memory and no host imports. Reach the gold gate, then use Restart. The player remembers the finish count when browser storage is available.

The export accepts one perspective scene with static cube entities and two named markers for spawn and goal. The browser profile provides tints, checker texels, movement bounds and the goal radius. The exporter rejects scene features outside that subset. The exported player uses its own small runtime and UI.

The separate [Luau host probe](luau-probe/README.md) exercises the engine's interpreted host and runtime limits in a browser.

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
