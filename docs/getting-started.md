# Getting started

Start in **Zeph3D Editor**. Open it from your shortcut or launch the editor executable. The **Projects** screen lets you create a game, open an existing project, or return to a recent one.

[Documentation](README.md) · [Zeph3D](../README.md)

## Create your first scene

1. On **Projects**, choose **New project**, enter a name, and choose a folder. **Initialize a local Git repository** is optional. Click **Create project**.
2. Open **Main** in the **Project** panel. In **Hierarchy**, choose **Add root** and search for **Cube**. Select the result to add it to the scene.
3. Select the cube, choose **Move** in the viewport, and drag an axis handle. Its local values update in **Inspector → Transform**. Press **Ctrl+Z** to undo.
4. Save with **Ctrl+S** and press **F5** to try the scene in the editor. Choose **Stop** in the viewport to return to editing.

Use **+ New scene** in the **Project** panel to add another scene. **Scene → Scene Settings** opens the current scene's settings.

## Try the Showcase

Choose **Open project** and open the `projects/showcase` folder or its `project.json` in the source checkout. In an open project, use **File → Open Project…**. Search the **Project** panel for a scene to try.

New projects use `project.zephproject` for project settings and an index of the JSON scene files under `scenes/`. Open the project folder or drop its `.zephproject` file onto the editor.

| Try this | Open this scene |
| --- | --- |
| Move a selected object and watch its Inspector values update. | **Editable Entity Workshop** |
| Pick a widget, change its caption, and test the menu at a target resolution. | **Signal Workshop**, then **Scene → Runtime UI editor** |
| Attach and edit an entity script. | **Luau Script Workshop**, then the entity's **Luau Script** component |
| Try a floor, trigger and filtered shelf. | **3D Collision Layers and Sensors** |

Run a scene inside the editor with **F5**. To see it in a separate player window, choose **Play → External Run → Run current scene externally**. Use **File → Close Project** to return to Projects. [More Showcase walkthroughs](showcase.md)

## Find the right tool

Press **F1** while editing or choose **Find a workflow** on the Projects screen. Search for what you want to do, such as “import a mesh,” “title screen,” or “map movement.” The results show where to go and can open the relevant panel.

See [Import assets](assets.md#import-in-the-editor), [Build a title screen](runtime-ui.md#build-a-title-screen), and [Write a Luau script](gameplay.md#use-luau-gameplay) for complete editor workflows. To let a script or AI work in an open editor window, see [Control a visible editor](editor-control.md#control-a-visible-editor).

## Build the editor from source

Use this when working on Zeph3D itself or when you need an editor executable from the current checkout. From the repository root with Rustup and a graphics driver installed:

```sh
cargo build --locked --release -p zeph-editor -p zeph-player --all-features
```

Open `target/release/zeph-editor` (`zeph-editor.exe` on Windows). The player built beside it is used for standalone launches. See [standalone player commands](showcase.md#standalone-player-from-a-terminal) and the [verification guide](verification.md) for engine development and automation.
