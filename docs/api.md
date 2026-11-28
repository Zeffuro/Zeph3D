# API reference

Use the Rust API reference for exact signatures and source links. For examples of how to use it in a game, start with the [gameplay guide](gameplay.md).

## Rust

<!-- zeph:rust-api -->

- [Gameplay component registration](../crates/zeph-render/src/components.rs) and [typed project edits](../crates/zeph-render/src/editing.rs).
- [Scene data and entity components](../crates/zeph-scene/src/lib.rs).
- [Fixed-step simulation scheduling](../crates/zeph-schedule/src/lib.rs).

## Scripting and editor integrations

- [Luau and project Rust script bindings](script-api.md).
- [Editor control protocol and typed edits](editor-control.md).

## Build the documentation

Install [mdBook](https://rust-lang.github.io/mdBook/guide/installation.html) (0.5.4) and Python 3, then use the existing Rust toolchain from the repository root.

```sh
python docs-support/build.py
python -m http.server 8765 --bind 127.0.0.1 --directory target/doc
```

Open [the local manual](http://127.0.0.1:8765/manual/). The build generates the manual, its search index, and the linked crate references. Static hosting serves the manual and generated crate directories together from the same build. Use `mdbook build` on its own when editing the guides after generating the API reference.

[Documentation](README.md)
