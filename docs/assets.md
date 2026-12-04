# Import and cook assets

Import assets in the editor or cook them with `zeph-cook`. Scene references use logical asset IDs.

[Documentation](README.md) · [Zeph3D](../README.md)

## Import in the editor

Drop one glTF or GLB from your file manager directly onto the editable **Viewport** to import it and place it where you release. Extract ZIP downloads to a folder and keep the model's buffers and textures in their original relative folders. The viewport and Console report the imported or reused asset ID and the new entity, which the editor selects in the Hierarchy. If the active scene changes or receives another edit during import, the model stays available in **Assets**. Drop the unchanged file again to place another instance using the cooked asset. Undo removes the placed entity and keeps the asset.

Drop files from your file manager onto the **Assets** dock. On Windows, **Import files…** also opens a picker for one or more files. Zeph3D copies supported sources and their dependencies into the project and cooks them in the background. Different files with the same name get separate IDs such as `mesh/model` and `mesh/model-2`. An unchanged re-drop selects the matching cooked asset. Choose any asset in the import result menu to reveal it.

Use **Grid** to browse texture thumbnails and shaded previews of cooked meshes and skinned models. The entity Inspector shows the assigned visual above its **Asset** field. Drag a compatible asset onto the preview or the field to assign it. **Edit → Editor Preferences → Appearance → Asset thumbnails** controls both views. You can still drag onto the Asset field with thumbnails off.

On Linux, drag files into the main editor window on Wayland or X11. To import a file already in the project's `source/` directory, use **Assets → Sources → Import source…**.

Drop PNG, JPEG or KTX2 files to create textures. The editor cooks PNG and JPEG with mipmaps using its bundled cooker. In the Runtime UI Inspector, choose the cooked texture for an Image widget or a panel background.

In **UI Design**, drop one PNG, JPEG or KTX2 from your file manager inside the canvas safe area to import it and place a new Image on the active page. If you switch pages or edit the scene during import, the texture stays available in **Assets**. Undo removes the widget and keeps the texture.

Enable **Generated** in Assets to see the shared textures created for imported glTF materials. Materials use those textures automatically, and manually imported textures appear in the main list.

The dock opens on **Assets**, which lists project assets by type. **Sources** lists original files and dependencies. Select a cooked asset and click **Show source** to find its original file. In **Sources**, select a supported file and click **Import source…** to prefill the import options. **Files** browses the project folders.

Create and edit WGSL in Assets and assign it to a mesh or Sprite in the Inspector. [Project surface shaders](project-shaders.md)

Drag a cooked mesh or animation into the viewport to place it at the preview marker. Select it in **Assets** and choose **Add to scene** to place a new entity at the editor camera target. The editor selects the new entity for further editing. Undo removes the placement and keeps the cooked asset available.

Drag a cooked texture into the viewport to place a Sprite. In an XY scene it lands on the scene plane. In a compatible 3D scene you can drop it directly onto a surface. Select the texture and choose **Add Sprite** to place it at the camera target.

Use **Import options** for a managed source when you need a custom ID, asset type, LODs, or a specific cooker executable. It accepts static glTF or GLB meshes, PNG, JPEG and KTX2 textures, skeletal animation from JSON, glTF or GLB, and 2:1 equirectangular HDR, PNG or JPEG environments.

To use an image skybox, import a 2:1 panorama as an **Environment**. In **Scene Settings → Environment and background**, enable HDR lighting, choose the cooked map, and apply the HDR settings. The map supplies the visible sky, reflections, and ambient light. The clear color applies when the view has no environment image.

Choose **HDR Environment** and use an unused `environment/` ID to cook a linear HDR asset. The source can be up to 4096 pixels wide. Cooking bakes directional diffuse lighting and GGX-filtered reflections from a sky up to 512 pixels wide. Open **Imported HDR Environment** in the Showcase and use **Inspector → Environment → Apply HDR settings** to switch between a cooked map and the built-in presets. Direct control uses `set_entity_hdr` with an `environment_map` asset ID. Re-cook the original `.hdr` to upgrade an older map.

After a mesh import finishes, select one or more entities and open **Inspector → Visual**. Use **Search cooked meshes** to find the new asset by its ID. Direct control can assign the same ID with a Visual `set_entity_property` edit. Undo restores the previous visuals. The cooked asset stays available for other entities, and a checked export includes it when the saved project references it.

Select an asset in **Assets** and choose **Move or rename…**. Enter an unused path under `assets/` with the same extension. Cooked assets, WAV, Luau, Wasm, and runtime UI JSON keep their logical IDs. The move takes effect immediately and leaves the scene revision unchanged. For WAV, Luau, Wasm, and runtime UI JSON, use the editor to move the file and share `assets/.zeph-runtime-locations.json` with the project. Cooked files carry their own IDs and can also be moved outside the editor. When a cooked file is absent from its standard path, Zeph3D looks for a unique file with the same ID. Export writes assets to their standard paths.

## Cook a static mesh

The cooker accepts static triangle meshes from glTF or GLB and writes a `.zasset` containing geometry, bounds, and source fingerprints. Open **Imported glTF Materials** in the showcase to see a panel with textured enamel, a cutout grille, and blended glass. The cooker preserves primitive material assignments and embeds mipmapped KTX2 textures for base color, metallic/roughness, normals, occlusion, and emissive. It accepts PNG and JPEG images from relative files, data URIs, and GLB buffer views. Each map can select its own TEXCOORD set.

Static and skinned glTF imports preserve `KHR_materials_emissive_strength`. Values above 1 increase the material’s emitted light in HDR. Enable bloom in the scene to turn sufficiently bright emission into a visible glow. To upgrade a previously imported model, select its file under **Assets → Sources**, then choose **Recook dependents** in its details. [glTF emissive strength extension](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_emissive_strength)

Open **glTF Texture Samplers** and use **Step** or **Play** to rotate the panel. The top row compares clamp, repeat, and mirrored repeat. The bottom row compares base-level nearest sampling, linear sampling within one mip level, and trilinear filtering. Each texture binding preserves its glTF wrap and filter settings, even when several bindings share an image. Older cooked meshes and authored materials keep nearest filtering with clamp addressing.

Open **glTF Surface Sidedness** for front and back views of single- and double-sided materials, including mirrored nodes and entities. Viewport picking skips hidden backs. Double-sided back faces reverse their shading normals. Negative scale values in the Inspector mirror an entity, and the gizmo preserves their signs. Earlier cooked meshes and explicit authored material overrides retain two-sided rendering.

Open **glTF Material UV Sets** to compare shared coordinates at upper left with per-map coordinates at upper right. The lower tiles show masked and blended materials. Normal mapping uses the normal texture's own coordinates to orient the tangent basis.

Open **HDR Textured Materials** to see that panel under warm and cool lights with cascaded shadows, ambient occlusion, and bloom. Cutouts cast patterned shadows, and blended surfaces composite in linear HDR before tone mapping. Edit the lights in **Inspector → Local lights**.

Use **Assets → Import options** with an unused `mesh/` ID when cooking files already staged under the project's `source` directory. Select the result under **Inspector → Visual** and choose **Cooked material** to use the imported surfaces. Checked export includes the mesh with its textures. The Assets dock reports when a tracked external image changes.

Select a cooked mesh and open **Details → Preview & materials** to inspect its shape and material slots before placing it. The geometry preview uses neutral lighting. Choose a material to see which maps it uses, its opacity mode, and its metallic and roughness values. Click a shared map to reveal the cooked texture in Assets. **Overview** shows the source files and dependency warnings.

If an edited model fails to parse, open **Assets → Sources → Review changes…**. Under **Source files to fix**, find the file and its error. The last successfully cooked model stays in the scene while you fix the source. Review changes again to reimport it.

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

## Cook a texture

The cooker converts PNG and JPEG files to mipmapped RGBA8 textures using sRGB by default. Use `--linear` for linear data. Pass an RGBA8, Basis UASTC, or ETC1S KTX2 file directly, or use `--ktx <executable>` to encode a PNG as Basis UASTC. RGBA8 and UASTC KTX2 files can use Zstandard supercompression. The cooker validates every mip and preserves the compressed payload for export.

```sh
cargo run --locked -p zeph-cook -- texture projects/showcase/source/checker.png texture/checker projects/showcase/assets/texture/checker.zasset
cargo run --locked -p zeph-player -- --scene checker
```

The player selects BC7 on compatible devices with block-aligned Basis assets and falls back to RGBA8. Pass `--texture-rgba8` to exercise the fallback on a device with BC7 support.

The player log reports each cooked texture’s upload format and mip payload size. Batch totals include every texture in the upload and show how many bytes belong to the largest mip levels.

The standalone player can opt into `--texture-mip-budget-mib` with AA off. It works in a player window with upscaling off and in benchmarks and sequence captures with `--camera-path`. In authored indexed HDR scenes without radiance cascades, the player starts eligible large textures at a smaller mip and raises their resolution using visible draw size, UV density, and texture filtering. Basis textures can use BC7 on supported adapters, with RGBA8 for mip extents that cannot use BC7 or when `--texture-rgba8` is set. Textures stay at full resolution if their reduced mip chain would save no GPU payload. Other windowed scenes use full-resolution textures within the specified budget. If the next scene exceeds the budget, the player reports the error and resumes the current scene. The budget covers uploaded texture payloads, including both images during a replacement. Mip changes become visible as transfers complete, so their exact frame can vary.

## Cook a skeletal animation

Open **Imported glTF Signal Arm** in the showcase to try its two named clips. In **Inspector → Animation playback**, choose a clip, optional blend target and weight, speed and looping. Apply the settings and choose **Preview in Play**. Save the project to include those settings in the standalone player.

To use your own rig, drag its GLB onto the viewport or import it through **Assets → Import options → Animation** with an `anim/` ID. For glTF files, keep the external buffers and textures alongside the source. Place the cooked asset on a Hierarchy entity and choose its clips under **Inspector → Visual → Animation playback**. **Create skinned scene** opens a standalone animation exercise. Direct editor control exposes `create_skinned_scene`, `set_animation_playback`, and the selected scene's `animation` details in `inspect`.

For a free biped with matching animations, download the Standard edition of Quaternius’s Universal Animation Library and import `Unreal-Godot/UAL1_Standard.glb`. Place it under your character root. In **Character Controller → Locomotion**, select that visual, assign `Idle_Loop` and `Walk_Loop`, and choose **Enable Locomotion**. This works in a Standard scene. [Quaternius download](https://quaternius.com/packs/universalanimationlibrary.html)

To add clips to a placed character, select its skinned visual in the Hierarchy and open **Visual → External animation clips**. Choose an animation from **From Assets**, drag a cooked animation onto **Clip source**, or enter the path to a glTF or GLB clip library. Windows also has a file picker. Choose **Add clips**, then select a new clip in Animation playback, Locomotion or an Animation State Machine. The editor assigns a new cooked copy to the selected visual and preserves its current playback and state bindings. Undo restores its previous asset.

The donor can contain a mesh or just the named rig and animation tracks. Joint names, parents and local rest transforms must match. Existing clip names and indices stay in place. If two different clips have the same name, rename the donor clip before importing. For a different rig, retarget the animation onto the character's skeleton in your animation tool first.

For Kenney Mini Characters Male C and the Quaternius Standard library, the offline preset prepares the character and a separate dance GLB from the two CC0 downloads. Add the prepared dance to the skinned visual with **External animation clips**. [Preparation guide](../tools/animation/README.md)

The importer supports one skinned triangle mesh with four influences per vertex and linear translation, rotation, and scale channels. **Textured Signal Arm** demonstrates independent material UVs, normal maps that follow the pose, a cutout grille, and overlapping translucent panes. **HDR Signal Arm** uses the same rig with lights, shadows, and bloom. Enable it on a skinned scene with **Inspector → Scene → HDR lighting**. Playback deforms the skin at fixed ticks. Animation-driven gameplay motion and events require separate authoring.

```sh
cargo run --locked -p zeph-cook -- anim projects/showcase/source/gltf-signal-arm.gltf anim/gltf-signal-arm target/gltf-signal-arm.zasset
cargo run --locked -p zeph-player -- --scene gltf-signal-arm
```

The original **Skinned Signal Arm** scene uses the version 1 JSON rig and two blended clips.
