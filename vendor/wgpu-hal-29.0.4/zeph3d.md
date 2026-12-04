# Zeph3D patch

This copy of wgpu HAL 29.0.4 comes from upstream commit e99f5305ded96ff7006f0714d043a7f735bd45c2. The crates.io archive checksum is `97ace1c17727311c22a46e4e3faf56ea6de81af99dcc839bdfb54857b94d448d`. The upstream licenses are included.

On Windows x64, the dynamic Direct3D 12 compiler can replay the embedded indexed material stages. The lookup runs after normal pipeline validation and HLSL generation. It requires the exact source, entry point, ordered arguments, profile, and loaded compiler build identifier. A miss goes through the normal DXC call. Static DXC and FXC use their existing paths.

`src/dx12/indexed_material_dxil/manifest.json` records the generated inputs, compiler builds, and outputs. Offline regeneration uses the exact compiler library for each build and runs the same `IDxcCompiler3::Compile` arguments on the recorded HLSL. Recheck the reflected inputs, resources, and render output whenever a stage changes. The compiler libraries are external to the build. Cargo embeds the recorded inputs and outputs without running DXC.
