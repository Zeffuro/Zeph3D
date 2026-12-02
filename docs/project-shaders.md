# Project surface shaders

Open [Harbor Ink](../projects/showcase/harbor-ink.project.json) to see a WGSL shader on a rigid mesh and a cutout Sprite. The second scene shows the same Sprite in an XY scene. Both use [the same project asset](../projects/showcase/assets/shader/harbor-ink.wgsl).

1. Open **Window > Scripts**. Choose **New Script… > Surface Shader (WGSL)**, enter a lowercase asset name such as `water`, and click **Create Shader**. Under **Files > Surface Shaders (WGSL)** you can reopen it or select another shader in the project. You can also use **New Surface Shader** in Assets or place an existing UTF-8 shader at a canonical path such as `assets/shader/water.wgsl`. Asset names accept lowercase letters, digits, hyphens and underscores.
2. Select a mesh, cube or Sprite in the Hierarchy and expand **Surface Shader** in the Inspector. Pick the asset or drag its Assets row onto the field. Choose **Built-in surface** to remove the assignment.
3. Use the Inspector controls to override parameters for that entity. **Reset** follows the asset default again. Save the project to keep assignments and overrides.
4. Edit the source and press **Ctrl+S** to validate, save and update the preview. Switch tabs to keep an unfinished draft open. Harbor Ink uses the RGB literal in `let lit` as its warm highlight. Change `vec3f(0.94, 0.61, 0.24)` to `vec3f(0.12, 0.82, 0.68)` to see the highlight change on both objects during Play. If validation fails, open **Problems** and select the reported line. Your draft stays open and the scene keeps its last working appearance. **Reload from Disk** applies external edits after the same validation.

Choose **Look up API** or press **Ctrl+F1** in the shader editor to browse the surface inputs, parameter declarations and copyable examples.

## Surface contract

Declare parameters using `// @param name float 0.60`, `// @param name bool true`, or `// @param name color 0.034 0.058 0.14 1.0`. Use up to eight unique names. Colors use linear RGBA values between zero and one. The declarations generate fields on `Params`.

Define `fn surface(input: Surface, params: Params) -> vec3f`. Return linear RGB. `Surface` supplies linear `color`, `uv`, world-space `normal` and a preview directional-light term `light`. The built-in wrapper samples the base texture where present and applies the Sprite alpha cutout at 0.5. Opaque meshes use their existing vertex and base-color inputs. The shader supplies color in place of Standard material lighting. Helper functions and constants can live in the source file.

## Rendering and export

The first surface path supports streamed Standard entity scenes with rigid opaque meshes and cutout Sprites. HDR, indexed mesh scenes, normal visualization, skinned geometry, and masked or blended mesh materials use the built-in appearance. Temporal AA falls back to the regular raster path on frames with active project shaders.

An assignment replaces the object's raster pipeline inside the existing pass. A shader boundary can split a merged draw. Projects with no assignments keep their original draws and passes. The renderer caches each compiled pipeline by shader revision, surface kind and target settings. Editing a parameter uses the existing pipeline.

Checked export copies referenced WGSL assets to canonical relative paths. The player validates and translates the source with its embedded Naga compiler, so a moved build can run without a shader SDK or a compiler executable on PATH. The engine's built-in shaders still follow its build-time compilation path.
