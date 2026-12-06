# Browser Luau host probe

This standalone Emscripten executable links the workspace's interpreted Luau host through `zeph_luau::Script`. It runs fixed scripts and checks their actual command batches and host errors.

Build the manifest for `wasm32-unknown-emscripten` with the repository Rust toolchain, an ABI-compatible Emscripten SDK, `--release` and `--locked`. Link with `em++` and `-fwasm-exceptions` to match the Luau library. Use `-sMODULARIZE=1`, `-sEXPORT_ES6=1` and `-sEXPORTED_FUNCTIONS=_main,_zeph_luau_probe` for a browser module with a factory. Call `_zeph_luau_probe` on the module returned by the factory. Each invocation owns and closes its VMs. The return value is zero on success or the failed check below. Unexpected host results also go to stderr.

| Scenario | Checks and failure codes |
| --- | --- |
| `0` | Typed snapshot update yields actor position `[42, 7, -4]`. `10` initializes the script, `11` checks the update. |
| `1` | Allowlisted sandbox and read/write grants. `20` checks initialization and missing globals, `21` checks reads, `22`–`25` reject writes to globals, math, the snapshot and the actor row, `26` denies a move of an immovable actor, `27` checks recovery, and `28`–`30` check initialization, reads and move denial with restricted grants. |
| `2` | Safepoint limits. `40` checks bootstrap interruption, `41` initializes the update script, `42` checks update interruption, and `43` checks a successful update on the same VM. |
| `3` | Heap limit. `50` initializes the script, `51` checks a small allocation, `52` checks the VM memory error, and `53` checks another small allocation on the same VM. |
| `4` | Runtime-entity query scope. `60` checks Luau raycasting and entity translation inside nested scopes, restoration when the inner scope exits, and rejection after the outer scope exits. |

An unknown scenario returns `1`.
