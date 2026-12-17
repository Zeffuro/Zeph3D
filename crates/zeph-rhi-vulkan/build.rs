use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let shaders = [
        ("vertex_color", zeph_rhi::SHADER),
        ("texture", zeph_rhi::TEXTURE_SHADER),
    ];
    let shared_wgsl = [
        ("lighting", zeph_rhi::LIGHTING_SHADER),
        ("standard_terrain", zeph_rhi::STANDARD_TERRAIN_SHADER),
        ("hdr_terrain", zeph_rhi::HDR_TERRAIN_SHADER),
        ("tonemap", zeph_rhi::TONEMAP_SHADER),
        ("screen_edges", zeph_rhi::SCREEN_EDGES_SHADER),
        ("fxaa", zeph_rhi::FXAA_SHADER),
        ("ascii", zeph_rhi::ascii::SHADER),
        ("particle", zeph_rhi::PARTICLE_SHADER),
        ("screen_overlay", zeph_rhi::SCREEN_OVERLAY_SHADER),
        ("hdr_overlay", zeph_rhi::HDR_OVERLAY_SHADER),
        ("hdr_world_guide", zeph_rhi::HDR_WORLD_GUIDE_SHADER),
        ("hdr_world_sprite", zeph_rhi::HDR_WORLD_SPRITE_SHADER),
        (
            "radiance_cascades_2d",
            zeph_rhi::radiance_2d::COMPUTE_SHADER,
        ),
        ("radiance_sprite_2d", zeph_rhi::radiance_2d::SPRITE_SHADER),
        ("radiance_cache_3d", zeph_rhi::radiance_3d::CACHE_SHADER),
        (
            "radiance_reconstruct_3d",
            zeph_rhi::radiance_3d::RECONSTRUCT_SHADER,
        ),
        ("radiance_scatter_3d", zeph_rhi::radiance_3d::SCATTER_SHADER),
    ];
    for (name, _) in shaders {
        println!("cargo::rerun-if-changed=../zeph-rhi/shaders/geometry/{name}.wgsl");
        println!("cargo::rerun-if-changed=../zeph-rhi/shaders/geometry/{name}.slang");
    }
    for path in [
        "geometry/coverage.wgsl",
        "lighting/lighting.wgsl",
        "lighting/directional_shadow.wgsl",
        "lighting/local_shadow.wgsl",
        "lighting/material_decals.wgsl",
        "lighting/material_decals_disabled.wgsl",
        "terrain/sampling.wgsl",
        "terrain/standard.wgsl",
        "terrain/hdr.wgsl",
        "lighting/radiance_cascades_2d.wgsl",
        "lighting/radiance_sprite_2d.wgsl",
        "lighting/radiance_3d/cache.wgsl",
        "lighting/radiance_3d/traversal.wgsl",
        "lighting/radiance_3d/pack.wgsl",
        "lighting/radiance_3d/reconstruct.wgsl",
        "lighting/radiance_3d/scatter.wgsl",
        "post_process/tonemap.wgsl",
        "post_process/screen_edges.wgsl",
        "post_process/fxaa.wgsl",
        "ascii/resolve.wgsl",
        "composition/particle.wgsl",
        "composition/screen_overlay.wgsl",
        "composition/hdr_overlay.wgsl",
        "composition/glyph_outline.wgsl",
        "composition/hdr_world_guide.wgsl",
        "composition/hdr_world_sprite.wgsl",
        "composition/sprite_outline.wgsl",
    ] {
        println!("cargo::rerun-if-changed=../zeph-rhi/shaders/{path}");
    }
    println!("cargo::rerun-if-changed=../zeph-rhi/shaders/visibility/indexed_hdr.wgsl");
    println!("cargo::rerun-if-changed=../zeph-rhi/shaders/visibility/input.wgsl");
    println!("cargo::rerun-if-changed=shaders/visibility/indexed_hdr.wgsl");
    println!("cargo::rerun-if-env-changed=SLANGC");
    println!("cargo::rerun-if-changed=shaders/visibility/draw.wgsl");
    println!("cargo::rerun-if-changed=shaders/visibility/material.wgsl");
    println!("cargo::rerun-if-changed=../zeph-rhi/shaders/visibility/material.wgsl");
    for name in [
        "oit_accumulate",
        "oit_resolve",
        "oit_resolve_single",
        "oit_resolve_msaa",
    ] {
        println!("cargo::rerun-if-changed=../zeph-rhi/shaders/visibility/{name}.wgsl");
    }
    if !matches!(
        env::var("CARGO_CFG_TARGET_OS")?.as_str(),
        "windows" | "linux"
    ) {
        return Ok(());
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR is missing")?);
    if env::var_os("CARGO_FEATURE_RENDER_BENCH").is_some() {
        println!("cargo::rerun-if-changed=../zeph-rhi/shaders/benchmark/render_bench.wgsl");
        let source = zeph_rhi::render_bench::SHADER;
        compile_wgsl(
            &output,
            "render_bench",
            source,
            naga::valid::Capabilities::empty(),
        )?;
    }
    if let Some(compiler) = env::var_os("SLANGC") {
        if Path::new(&compiler).is_file() {
            println!("cargo::rerun-if-changed={}", Path::new(&compiler).display());
        }
        for (name, _) in shaders {
            let mut command = Command::new(&compiler);
            command
                .arg(format!("../zeph-rhi/shaders/geometry/{name}.slang"))
                .args([
                    "-target",
                    "spirv",
                    "-profile",
                    "spirv_1_5",
                    "-entry",
                    "vs_main",
                    "-entry",
                    "fs_main",
                ]);
            if name == "texture" {
                command.args(["-entry", "vs_blend", "-entry", "fs_blend"]);
            }
            let status = command
                .args(["-fvk-use-entrypoint-name", "-fvk-invert-y", "-o"])
                .arg(output.join(format!("{name}.spv")))
                .status()?;
            if !status.success() {
                return Err(format!("Slang compilation for {name} failed with {status}").into());
            }
        }
    }
    let wgsl = if env::var_os("SLANGC").is_some() {
        &[][..]
    } else {
        &shaders[..]
    };
    let visibility_material = format!(
        "{}\n{}\n{}",
        zeph_rhi::MATERIAL_SHADER,
        zeph_rhi::VISIBILITY_MATERIAL_SHADER,
        include_str!("shaders/visibility/material.wgsl")
    );
    let indexed_lighting = format!(
        "{}\n{}\n{}",
        zeph_rhi::LIGHTING_SHADER,
        zeph_rhi::INDEXED_HDR_WGSL,
        include_str!("shaders/visibility/indexed_hdr.wgsl")
    );
    let remaining = [
        ("material", zeph_rhi::MATERIAL_SHADER),
        ("visibility", include_str!("shaders/visibility/draw.wgsl")),
        ("visibility_material", visibility_material.as_str()),
        ("oit_resolve", zeph_rhi::INDEXED_OIT_RESOLVE_WGSL),
        ("oit_resolve_msaa", zeph_rhi::INDEXED_OIT_RESOLVE_MSAA_WGSL),
    ];
    for &(name, source) in wgsl.iter().chain(&shared_wgsl).chain(&remaining) {
        let capabilities = if matches!(name, "visibility" | "visibility_material") {
            naga::valid::Capabilities::IMMEDIATES
        } else {
            naga::valid::Capabilities::empty()
        };
        compile_wgsl(&output, name, source, capabilities)?;
    }
    compile_indexed_lighting(&output, &indexed_lighting)?;
    Ok(())
}

fn compile_indexed_lighting(output: &Path, source: &str) -> Result<(), Box<dyn std::error::Error>> {
    use naga::{
        ShaderStage::{Fragment, Vertex},
        back::{pipeline_constants::process_overrides, spv},
        valid::{Capabilities, ValidationFlags, Validator},
    };

    let shader = naga::front::wgsl::parse_str(source)?;
    let info =
        Validator::new(ValidationFlags::all(), Capabilities::IMMEDIATES).validate(&shader)?;
    let options = spv::Options::default();
    let constants = Default::default();
    for (stage, entries) in [
        (
            Vertex,
            &[
                "vs_hdr_indexed_material",
                "vs_hdr_indexed_mask",
                "vs_hdr_indexed_radiance",
                "vs_hdr_indexed_radiance_mask",
                "vs_hdr_indexed_blend",
                "vs_hdr_indexed_shadow",
                "vs_hdr_indexed_shadow_far",
                "vs_hdr_indexed_local_shadow",
                "vs_hdr_indexed_material_basis",
                "vs_hdr_indexed_mask_basis",
                "vs_hdr_indexed_radiance_basis",
                "vs_hdr_indexed_radiance_mask_basis",
                "vs_hdr_indexed_blend_basis",
                "vs_hdr_indexed_shadow_basis",
                "vs_hdr_indexed_shadow_far_basis",
                "vs_hdr_indexed_local_shadow_basis",
            ][..],
        ),
        (
            Fragment,
            &[
                "fs_hdr_shadow",
                "fs_hdr_indexed_shadow_mask",
                "fs_hdr_surface",
                "fs_hdr_indexed_weighted",
                "fs_hdr_indexed_weighted_ao",
                "fs_hdr_indexed_solid",
                "fs_hdr_indexed_solid_ao",
                "fs_hdr_coverage",
                "fs_hdr_coverage_ao",
                "fs_hdr_material",
                "fs_hdr_material_ao",
            ][..],
        ),
    ] {
        for &entry in entries {
            let (module, info) =
                process_overrides(&shader, &info, Some((stage, entry)), &constants)
                    .map_err(|error| format!("compact indexed lighting shader {entry}: {error}"))?;
            let pipeline = spv::PipelineOptions {
                shader_stage: stage,
                entry_point: entry.to_owned(),
            };
            let words = spv::write_vec(&module, &info, &options, Some(&pipeline))
                .map_err(|error| format!("compile indexed lighting shader {entry}: {error}"))?;
            write_spv(output, &format!("indexed_lighting_{entry}"), words)?;
        }
    }
    Ok(())
}

fn compile_wgsl(
    output: &Path,
    name: &str,
    source: &str,
    capabilities: naga::valid::Capabilities,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut validator =
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), capabilities);
    let shader = naga::front::wgsl::parse_str(source)?;
    let info = validator.validate(&shader)?;
    let words = naga::back::spv::write_vec(&shader, &info, &Default::default(), None)?;
    write_spv(output, name, words)?;
    Ok(())
}

fn write_spv(output: &Path, name: &str, words: Vec<u32>) -> std::io::Result<()> {
    let bytes: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    fs::write(output.join(format!("{name}.spv")), bytes)
}
