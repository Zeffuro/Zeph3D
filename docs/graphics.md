# Graphics and player settings

Use **Project → Project Settings → Player** to set frame pacing, shadows and upscaling for the game. Try them through **Play → External Run**. See [standalone player commands](showcase.md#standalone-player-from-a-terminal) for backend selection from a terminal.

[Documentation](README.md) · [Zeph3D](../README.md)

Set `ZEPH_WGPU_SOFTWARE_ADAPTER=1` to require a software adapter for a wgpu player launch. On Windows, set `WGPU_BACKEND=dx12` and launch the player with `--backend wgpu` to test WARP.

## DLSS Quality on Windows

DLSS Quality, Balanced and Performance are opt-in for perspective HDR scenes on supported NVIDIA adapters using Windows Direct3D 12 or Vulkan. In the Windows editor, open **Project Settings → NVIDIA DLSS** to enable it for the title and set up the verified Streamline 2.14.16 runtime with the current Zeph3D bridge. Choose the tier, render scale, and optional model preset in the Player defaults or the game's graphics menu. External Vulkan runs use wgpu's Vulkan renderer when DLSS is available. The native Vulkan renderer handles Vulkan runs with DLSS disabled or unavailable.

Use `--upscaling dlss-balanced`, `--render-scale 62` and `--dlss-model preset-k` to override those settings for one launch. Render scale is a percentage of the output dimensions, bounded by the SDK. It defaults to `recommended`. The available model requests are `auto`, `preset-j`, `preset-k` and `preset-m`. The player reports the input dimensions and requested preset. The current bridge is required for overrides.

An engine or studio build can prepare the matching Zeph bridge once with CMake and MSVC. Copy the resulting bridge beside the editor and packer when handing those tools to designers. They can set up DLSS without a C++ toolchain.

```powershell
cargo build --locked --release -p zeph-editor -p zeph-player -p zeph-pack
target/release/zeph-pack dlss info
target/release/zeph-pack dlss build-bridge C:/path/to/streamline-sdk-v2.14.16.zip crates/zeph-rhi-wgpu/native/streamline target/release
target/release/zeph-pack dlss install --studio-authorized --archive C:/path/to/streamline-sdk-v2.14.16.zip --project C:/path/to/project.json
```

Setup can reuse a studio-authorized official ZIP or download it directly from the pinned NVIDIA release. Review the [Streamline license](https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/license.txt), [RTX SDK terms](https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/external/ngx-sdk/license.txt) and [Reflex terms](https://github.com/NVIDIA-RTX/Streamline/blob/v2.14.16/external/reflex-sdk-vk/reflex.license.txt) first. Public engine downloads omit NVIDIA files. Only choose **Include if available** or **Require inclusion** in the export dock for a title authorized to distribute the verified files. The corresponding headless options are `--nvidia if-available` and `--nvidia require`. The packer defaults to omission. A packaged player uses the runtime beside its executable and falls back to native anti-aliasing when the runtime, adapter or scene is unavailable.

NVIDIA Reflex works with native-resolution rendering or with DLSS. The default is Off. Frame Generation requires the optional Frame Generation files, borderless mode, DLSS and Reflex. It pauses while the pause menu, settings or stats overlay is visible. The final SDK report counts generated frames separately from rendered frames.

The project UUID stays the same across rename, checkout and export. An optional NVIDIA application ID is a separate value issued by NVIDIA. Confirm the title's notification and branding obligations before public distribution.

## FSR Quality on Windows

FSR Quality is opt-in for supported perspective HDR scenes in the Direct3D 12 player. Build the bridge with MSVC, CMake and the [AMD FSR SDK 2.4.0](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/releases/tag/v2.4.0).

```powershell
cmake -S crates/zeph-rhi-wgpu/native/fidelityfx -B target/fidelityfx -A x64 -DFIDELITYFX_KIT=C:/path/to/sdk/Kits/FidelityFX
cmake --build target/fidelityfx --config Release
cargo build --locked --release -p zeph-player
```

Place `zeph_fidelityfx.dll`, `amd_fidelityfx_loader_dx12.dll` and `amd_fidelityfx_upscaler_dx12.dll` in a `fidelityfx` directory beside `zeph-player.exe`. Use `--upscaling fsr-quality` or set the project or player preference to `"upscaling": "fsr_quality"`. Changing the setting takes effect on restart. The player reports the selected SDK provider and preserves the selected anti-aliasing setting when FSR is unavailable.

## XeSS Super Resolution on Windows

XeSS Quality, Balanced and Performance are available for perspective HDR launches in the Direct3D 12 player. Build the optional bridge with MSVC, CMake and the [Intel XeSS SDK](https://github.com/intel/xess/releases/tag/v3.0.2).

```powershell
cmake -S crates/zeph-rhi-wgpu/native/xess -B target/xess -A x64 -DXESS_HEADERS=C:/path/to/sdk/inc/xess
cmake --build target/xess --config Release
```

Place `zeph_xess.dll` and Intel's `libxess.dll` in an `xess` directory beside `zeph-player.exe`. Keep the SDK license and notices with the runtime when distributing it. Choose a tier and render scale in **Project Settings → Player** or in the game's graphics menu. The launch options are `--upscaling xess-quality`, `xess-balanced` and `xess-performance`. The player queries the SDK for the render size and applies changes on restart. It preserves the selected anti-aliasing when the runtime is unavailable.

## Materials and viewport diagnostics

Open **Anti-Aliasing Edge Workshop** and use the viewport's anti-aliasing menu to compare **AA Off**, **FXAA**, **MSAA 4×**, and **Temporal AA** without restarting the scene. Try **HDR Signal Arm** in Play to see temporal AA on a deforming rig, or **Moving Indexed HDR** to see it on moving opaque and masked panels. Toggle **HDR lighting** in the Scene Inspector of **Moving Indexed HDR** to compare LDR on the same animation. **Indexed HDR Workshop** reuses history as the camera moves over a stable pose. Use **Crossing Glass Workshop** for weighted indexed glass. HDR diagnostic views use the workspace's usual anti-aliasing setting.

Open **View → Motion vectors** and click **Step** in **Parented Cube Transforms**, **Textured Signal Arm**, **HDR Signal Arm**, or **Moving Indexed HDR**. To see the indexed LDR path, turn off **HDR lighting** in the Inspector for **Moving Indexed HDR**. Gray marks stationary geometry, red and green show signed horizontal and vertical movement, and magenta marks rejected history. Use an orbit in **HDR Bloom** to inspect camera motion. The diagnostic uses an unjittered image, and turning it off restores the selected anti-aliasing mode.

Open **Grazing Texture Filtering** and switch **Inspector → Scene → Material anisotropy** between **Off** and **8×** to compare stripe detail at a shallow angle. The scene supports Off, 2×, 4×, 8× and 16×. It applies the limit to trilinear material maps and keeps the declared wrap modes. Authored materials can opt into trilinear sampling with `"trilinear": true`. Direct control accepts `set_material_anisotropy` with `scene` and a numeric `anisotropy` from 1 to 16 using these levels.

Open **Foliage Coverage Workshop**, enable **MSAA 4×**, and use **Inspector → Scene → Alpha-to-coverage** to compare the fern edges with cutoff-only masking. An authored material can opt in individually with `"alpha_mode": "coverage"`. AA Off, shadows, and single-sample AO geometry use the regular alpha cutoff. The scene control is also available as `set_scene_alpha_to_coverage`.

Open **Textured Material Swatches** to compare base color, metallic/roughness, both maps, and constant factors on the same mesh. Assign an existing material through **Inspector → Visual → Material**. Define version 1 materials in the project's `materials` map and reference them from mesh visuals. Base-color maps use sRGB. Metallic/roughness maps use linear data with roughness in green and metalness in blue.

Open **Normal, Occlusion, and Emissive Maps** to compare each role and all five maps together. `normal_texture` uses linear RGB and `normal_scale` controls its strength. `occlusion_texture` uses linear red and `occlusion_strength` controls how much it dims ambient lighting. `emissive_texture` uses sRGB and multiplies the linear `emissive` RGB factor. An emissive factor also works without a map.

Open **Material Cutout and Transparency** to compare cutout holes, overlapping translucent plates, opaque occlusion, and a blended material with detail maps. In a material definition, choose `alpha_mode` as `opaque`, `mask`, or `blend`. `opacity` scales mesh and base-color texture alpha. `alpha_cutoff` controls the mask threshold and defaults to `0.5`. Blended objects sort by camera depth and are intended for layered objects. The Inspector and direct control can assign any of the authored materials.

Open **HDR Entity Workshop** to see those material modes under scene lights and shadows. **Inspector → Scene → HDR lighting** enables the same renderer for supported entity scenes. Set exposure, sunlight, environment and effects in the Inspector, or edit the scene's `hdr` settings through `set_entity_hdr`.

## Inspect cooked mesh visibility

Open **Cooked Mesh Visibility** in the showcase and orbit the viewport. The scene uses 16,384 instances of the cooked Beacon mesh. The **Profiler** shows the candidate count, frustum pass and indexed draw on GPU-capable wgpu adapters. Native Vulkan and the wgpu fallback cull on the CPU and draw the surviving instances with the same indices. The standalone scene orbits automatically.

Open **Indexed HDR Workshop** for the cooked material panel under cascaded and local shadows, ambient occlusion and bloom. In the Scene Inspector, enable **Use cooked materials** on an indexed mesh scene to make **HDR lighting** available. The same edit is available through `set_entity_hdr`. Opaque and cutout ranges cast shadows. The Profiler shows the visibility and lighting passes and the total caster submissions across shadow tiles.

Open **Indexed Glass Workshop** and orbit to see the cyan and amber layers change order around the opaque rail and cutout trim. Cooked blended primitives sort back to front across visible instances in both the standard and HDR paths. The Profiler reports the sorted draw runs and submitted blend instances.

Open **Crossing Glass Workshop** to compare transparency on intersecting panes. Use **Inspector → Scene → Indexed transparency** to switch between surface sorting and weighted blending. Weighted mode estimates the visible layer colors per pixel and keeps opaque and cutout depth in both AA modes. If the attachments are unsupported, the renderer uses sorted blending. The Profiler shows the effective mode and weighted attachment size. Direct editor control exposes `set_visibility_transparency`.
