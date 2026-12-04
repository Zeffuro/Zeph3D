# Showcase walkthroughs

Open the Showcase project in Zeph3D and search the **Scenes** panel by scene name. See [Getting started](getting-started.md#try-the-showcase) for opening the project.

## Scene walkthroughs

Open **2D Radiance Cascades** to see colored light from three emitters and shadows from thin walls. One emitter and one wall move over a four-second loop. The light follows the canvas when the window is resized.

To enable this lighting on a `sprite_tiles` scene, add `radiance_cascades` inside `geometry`. Set `resolution` to the light grid size, from 1 to 128 cells per axis, and `ambient` to a linear RGB multiplier. Author up to 64 opaque `blocks` using `[left, top, right, bottom]` bounds in canvas coordinates. Omit `emission` for a dark blocker, or supply a linear RGB emission value. A block can move with `motion`, which takes an `[x, y]` `offset` and a positive `period_seconds`. It reaches the offset halfway through the period and returns to its starting bounds at the end. The result modulates the canvas sprites and tiles, and screen overlays retain their original colors.

The `hybrid` scene starts at an isometric angle with a cooked mesh and camera-facing sprites in the same world. Press **I** to switch projection, and click an object to select it.

Open **Paper Grove** as a project to try upright tree sprites in a 3D scene. Select **Pines → Trailhead pine** and orbit the tree. Switch between **Trailhead** and **Hillside** to see how the canopy looks from above. The transparent pine was rendered from a CC0 model. The rocks use a 3D mesh from the same pack. [Paper Grove project](../projects/showcase/paper-grove.project.json) · [Kenney Nature Kit](https://kenney.nl/assets/nature-kit)

Open **Translucent World Sprites** to see overlapping camera-facing signal rings. **Inspector → Scene → World sprites** edits the position, size, tint and opacity of each ring. The `set_hybrid_sprite` editor action takes a scene ID, a zero-based `index`, and the complete `sprite` object.

Open **HDR World Sprites** to see the rings blend around the beacon before exposure, bloom and tone mapping. Toggle **Inspector → Scene → HDR lighting** to compare the two renderers in the same scene. With **Temporal AA**, the beacon contributes motion history and the rings blend against scene depth after the temporal resolve.

Hybrid sprites share one cooked texture. Set `"alpha_mode": "blend"` for fractional texture or tint alpha. The renderer draws opaque geometry first, then sorts blended surfaces back to front by camera depth. Texture holes pass through selection using the base mip. A hybrid scene using an opaque texture can mix opaque and blended sprites.

The `physics-2d` and `physics-3d` scenes run rigid bodies through the fixed update. Press **D** to show collider outlines and **R** to replay the scene from its initial state.

Open **2D Double Pendulum** or **3D Hinged Platform** to try physics joints. In the editor, **Inspector → Physics hinges** edits body indices, local anchors, 3D axes and collision between the connected bodies. Use **Apply hinges** to commit one undoable edit. **Collider view** also shows the hinge markers.

Open **2D Capsule Colliders** or **3D Capsule and Cylinder Colliders** to try the rounded shapes. In **Inspector → Physics colliders**, choose a body, shape and dimensions, then use **Apply collider**. Capsules and cylinders follow the body's local Y axis. Capsule half height measures from the midpoint to a cap center. Cylinder half height measures to a flat end.

Open **3D Collision Layers and Sensors** to compare a floor, a pass-through trigger, and a shelf that ignores the player layer. Use **Inspector → Physics colliders → Manage collision layers…** to name layers. **Membership** sets which layers the body belongs to. **Mask** sets which layers it accepts. Two bodies interact when both masks accept the other body's membership. **All layers** includes future layers. **Choose layers** starts with the currently defined layers selected when switching from All. Use the checkboxes to narrow the selection or **Clear selection** to match nothing, then **Apply filter**. A **Sensor** reports overlaps and lets bodies pass through. The layer ID stays fixed when you edit the display name.

Open **2D Slider Rail and Fixed Payload** or **3D Slider Lift and Fixed Payload** to try the fixed and slider joints. **Inspector → Fixed and slider joints** edits the two body-local frames, contact behavior and optional travel limits. Collider view shows the slider rails in green and fixed frames in magenta.

The `spatial-audio` scene streams a chime from the gold emitter as it moves past the cyan listener. Use `--mute` for silent interactive playback.

The `gameplay-reload` scene moves an ECS actor on each fixed tick. The regular player and standalone exports use statically linked Rust gameplay.

The `hdr-lighting` scene lights the cooked beacon and two material spheres with a moving sun and an environment map. **L** cycles lighting and debug views, **E** switches the environment, and **[** and **]** adjust exposure.

Open **Point and Spot Lighting** to compare falloff and cone edges. In **Inspector → Local lights**, edit position, linear color, intensity and range. Spotlights also have a world direction and inner and outer cone angles. **Apply lights** records one undoable edit. **Preview local lights only** isolates their contribution in the editor. The player also supports `--lighting-view local_lights`.

Open **Local Shadow Workshop** to compare a point light's cube shadow and a spotlight's cutout shadow. Enable **Cast shadows** on a local light and apply the edit. The scene can use up to eight 512×512 shadow tiles. A spot light uses one tile and a point light uses six. **Preview local shadow visibility** isolates the shadow factor, also available through `--lighting-view local_shadows`.

In **Attached Light Workshop**, move **Light Rig** in the Hierarchy to move both lights and their shadows. Use **Attachment** under **Inspector → Local lights** to choose an entity or **World**, then click **Apply lights**. An attached light uses the entity's local position and direction. The `set_local_lights` command accepts the stable entity ID in `attached_to`.

Open **Distance Fog** and expand **Inspector → Fog**. Set the near and far distances, color and strength, then choose **Apply fog**. **Preview fog factor** displays the amount of fog in grayscale. The player exposes the same view as `--lighting-view fog`.

Open **Height Fog** and expand **Inspector → Height fog**. Set the world-space base height, density and half-height, the distance above the base where density drops by half. **Preview fog factor** shows the combined opacity when both fog types are present.

Open **HDR Bloom** to compare bright and subdued emissive swatches. Set Threshold and Intensity in **Inspector → Bloom**, then choose **Apply bloom**. **Preview bloom only** isolates the glow. The player exposes the same view as `--lighting-view bloom`.

Open **3D Radiance Cascades** to see emissive surfaces light the floor around a thin blocker. In **3D Radiance Materials**, light from a textured emitter passes through a perforated screen and illuminates the patterned tiles below. The double-sided tile reflects indirect light on its visible back face.

Set `radiance_cascades` in `hdr_lighting` scene geometry with `rays_per_receiver` from 64 to 256, or use an empty object for 256. Moving or resizing the camera reuses the scene's lighting cache. Indirect light shades flat HDR geometry and streamed opaque or cutout materials. The ray pass samples base-level textures for emissive color and binary cutout opacity.

**3D Radiance Indexed** shows four lanterns drawn as cooked mesh instances. The indexed renderer applies indirect light at the active mesh detail level. In indexed mesh and authored scenes, set `radiance_cascades` inside the scene's `hdr` settings. Changes to geometry, instance transforms or materials rebuild that scene's lighting cache.

The planner allows up to 128 MiB of radiance buffers per scene. An oversized plan reports its required bytes and the limit. Graphics devices also enforce their own buffer and dispatch limits. The optional `rays_per_receiver` setting accepts 64–256 and defaults to 256. A lower ray count reduces the trace workload and can help a scene fit the budget.

Open **HDR Color Grading** and expand **Inspector > Color grade**. Adjust warmth and tint for a cast across the scene, or open **Tonal ranges** to color shadows, midtones and highlights separately. Black point and white point set the input levels. Contrast, saturation and RGB gain are also available. **Preview ungraded** switches to the original colors for comparison. The player exposes the same view as `--lighting-view ungraded`.

Open **Screen-Space Ambient Occlusion** and expand **Inspector → Ambient occlusion** to adjust the world-space radius and intensity. The AO factor and linear depth views are also available in the player with `--lighting-view ao` and `--lighting-view depth`.

Open **Directional Shadow Cascades** and expand **Inspector → Directional shadows** to edit the split, blend width and far depth. **Preview cascade zones** shows near and far coverage, while **Preview shadow depth** shows the two tiles. The player supports `--lighting-view cascades` and `--lighting-view shadow`.

The `scripted-motion` scene moves three actors through a fixed-tick formation. Default builds run the formation in Rust. Enable `luau` to run the project's script or `luau-jit` to enable native code generation on supported CPUs.

The `plugin-motion` scene shows three shuttles on separate tracks. Enable `wasm` to run the project's WebAssembly plugin. The default player uses the equivalent Rust motion.

The `visibility-grid` scene submits 100 world-space cubes. Orbit or zoom to change the frustum. Capable wgpu adapters cull the cubes in a compute pass and draw the result with indexed indirect instancing. The ash/Vulkan renderer and lower-capability wgpu adapters use the CPU frustum check.

## Standalone player from a terminal

From the workspace root, with Rustup and a graphics driver installed:

```sh
cargo run --locked -p zeph-player
cargo run --locked -p zeph-player -- --backend wgpu
```

The player opens the depth-tested cube by default. Press **Tab** to cycle through showcase scenes. Press **Space** to pause animation, use the **arrow keys** to orbit, use **+** and **−** to zoom, and press **Esc** to close the window. Run with `--list-scenes` to see every scene ID.

Native Vulkan is the default for windowed playback on Windows and Linux. Presentation requires Vulkan 1.3 and swapchain maintenance1 so the player can wait for presentation during resizing and shutdown. On Windows, the player retries with Direct3D 12 when the default Vulkan renderer cannot initialize. Explicit backend selection still applies. Choose `--backend wgpu` for Direct3D 12 on Windows, Vulkan on Linux, or Metal on macOS.

For standalone wgpu playback and captures on a machine with multiple GPUs, set `WGPU_POWER_PREF=low` to prefer a lower-power adapter or `WGPU_POWER_PREF=high` to prefer a high-performance adapter. The default is `high`. The player prints the selected adapter and graphics API.

Press **F3** to toggle FPS, frame time, p95, CPU preparation time, and render settings. Start with `--stats` to show the overlay immediately. Add `--gpu-timing` for GPU time. Timestamp readback can affect live FPS, so use a separate headless run for repeatable comparisons.
Use `--size 1920x1080` to request a window size in physical pixels or set the exact size of a headless benchmark.

The Display and Graphics menu offers VSync and frame limits. Choose VSync Off and Unlimited for uncapped rendering where immediate presentation is supported. Streamline-owned swapchains use VSync On. Frame limits apply to rendered frames.

In **Project Settings → Player**, use **Shadows** to follow the scene or disable directional and local shadows. **Engine / Scene defaults** clears the project player overrides. **Highest** enables 4× MSAA, full foliage and authored effects at native render resolution. **External Run** offers the same presets for a single launch.

## Add an engine development fixture

Open [project.zephproject](../projects/showcase/project.zephproject) to browse the scene index. Add a JSON file under [scenes](../projects/showcase/scenes) with a unique ID, a title, a linear RGB background, and a geometry configuration. Add its ID and relative path to `scene_files`. Pair each new visible engine feature with a showcase scene or interaction so it can be exercised from the player.

```sh
cargo run --locked -p zeph-player -- --list-scenes
cargo run --locked -p zeph-player -- --scene triangle
cargo run --locked -p zeph-player -- --project projects/showcase --scene cube --frames 120 --gpu-timing
```

`--frames` advances animation at fixed 1/60-second steps and exits after the requested number of presentations. `--gpu-timing` uses GPU timestamps and waits for readback. `--validation` enables graphics API diagnostics. Native Vulkan validation needs `VK_LAYER_KHRONOS_validation` from the Vulkan SDK or a portable layer installation.
