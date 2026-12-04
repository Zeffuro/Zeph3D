# Getting started

Start in **Zeph3D Editor**. Open it from your shortcut or launch the editor executable. The **Projects** screen lets you create a game, open an existing project, or return to a recent one.

[Documentation](README.md) · [Zeph3D](../README.md)

## Create your first scene

1. On **Projects**, choose **New project**, enter a name, and choose a folder. **Initialize a local Git repository** is optional. Click **Create project**.
2. Open **Main** in the **Scenes** panel. In **Hierarchy**, choose **Add root** and search for **Cube**. Select the result to add it to the scene.
3. Select the cube, choose **Move** in the viewport, and drag an axis handle. Its local values update in **Inspector → Transform**. Press **Ctrl+Z** to undo.
4. Save with **Ctrl+S** and press **F5** to try the scene in the editor. Choose **Stop** in the viewport to return to editing.

Use **+ New scene** in the **Scenes** panel to add another scene. **Scene → Scene Settings** opens the current scene's settings.

## Try the Showcase

Choose **Open project** and open the `projects/showcase` folder or its `project.zephproject` file in the source checkout. In an open project, use **File → Open Project…**. Search the **Scenes** panel for a scene to try.

New projects use `project.zephproject` for project settings and an index of the JSON scene files under `scenes/`. Open the project folder or drop its `.zephproject` file onto the editor.

| Try this | Open this scene |
| --- | --- |
| Move a selected object and watch its Inspector values update. | **Editable Entity Workshop** |
| Pick a widget, change its caption, and test the menu at a target resolution. | **Signal Workshop**, then **Scene → Runtime UI editor** |
| Attach and edit an entity script. | **Luau Script Workshop**, then the entity's **Luau Script** component |
| Try a floor, trigger and filtered shelf. | **3D Collision Layers and Sensors** |

Run a scene inside the editor with **F5**. To see it in a separate player window, choose **Play → External Run → Run current scene externally**. Use **File → Close Project** to return to Projects. [More Showcase walkthroughs](showcase.md)

## Find the right tool

Press **F1** while editing or choose **Find a workflow** on the Projects screen. Search for a task, a panel, or a related editor command ID. Use **Up** and **Down** to choose a result and **Enter** to open its panel in an open project. **Read manual** opens the selected workflow in the online guide.

Open **Documentation** or **GitHub** from the Help menu or the Projects screen.

See [Import assets](assets.md#import-in-the-editor), [Build a title screen](runtime-ui.md#build-a-title-screen), and [Write a Luau script](gameplay.md#use-luau-gameplay) for complete editor workflows. To let a script or AI work in an open editor window, see [Control a visible editor](editor-control.md#control-a-visible-editor).

## Build the editor from source

Use this when working on Zeph3D itself or when you need an editor executable from the current checkout. From the repository root with Rustup and a graphics driver installed:

```sh
cargo build --locked --release -p zeph-editor -p zeph-player --all-features
```

Open `target/release/zeph-editor` (`zeph-editor.exe` on Windows). The player built beside it is used for standalone launches. See [standalone player commands](showcase.md#standalone-player-from-a-terminal) and the [verification guide](verification.md) for engine development and automation.

### Build a portable Windows x64 release

Use a Windows MSVC toolchain to build the editor and its shipping tools with the Visual C++ runtime linked into the executables.

```powershell
cargo --config 'target.x86_64-pc-windows-msvc.rustflags=["-C","target-feature=+crt-static"]' build `
  --locked --release --all-features --target x86_64-pc-windows-msvc `
  -p zeph-editor -p zeph-player -p zeph-cook -p zeph-pack
```

Open `zeph-editor.exe` from `target/x86_64-pc-windows-msvc/release` and export with its neighboring player. SDK-free packages from that player have no separate Visual C++ runtime dependency. Optional vendor SDKs can have their own runtime requirements.
