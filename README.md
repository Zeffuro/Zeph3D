# Zeph3D

Zeph3D is a Rust game engine and editor with native Vulkan and portable wgpu renderers. The [Showcase](projects/showcase/project.zephproject) includes working scenes for renderer features, gameplay and editor workflows.

Open **Zeph3D Editor** and choose **New project**, or open `projects/showcase` to try the examples. Open a scene from the **Scenes** panel and press **F5** to play. [Getting started](docs/getting-started.md)

## Learn and build

- [Online manual](https://zeffuro.github.io/Zeph3D/) and [generated Rust API reference](https://zeffuro.github.io/Zeph3D/manual/api.html).
- [Documentation index](docs/README.md) covers the editor, assets, graphics and verification.
- [Build a title screen](docs/runtime-ui.md#build-a-title-screen) with named pages, widgets and navigation.
- [Write gameplay](docs/gameplay.md) in Rust, Luau or WebAssembly.
- [Control a visible editor](docs/editor-control.md#control-a-visible-editor) from AI or a local script using the typed control protocol.

Working on Zeph3D itself? See [build from source](docs/getting-started.md#build-the-editor-from-source) and [development checks](docs/verification.md#development-checks).

## License

Zeph3D is licensed under the [MIT License](LICENSE). The [bundled editor fonts](apps/zeph-editor/fonts), [runtime fonts](crates/zeph-text/fonts), and [vendored dependencies](vendor) carry their own license notices.
