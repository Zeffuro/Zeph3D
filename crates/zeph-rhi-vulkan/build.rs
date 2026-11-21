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
    let lighting = [
        ("lighting", zeph_rhi::LIGHTING_SHADER),
        ("tonemap", zeph_rhi::TONEMAP_SHADER),
    ];
    for (name, _) in shaders {
        println!("cargo::rerun-if-changed=../zeph-rhi/src/{name}.wgsl");
        println!("cargo::rerun-if-changed=../zeph-rhi/src/{name}.slang");
    }
    for (name, _) in lighting {
        println!("cargo::rerun-if-changed=../zeph-rhi/src/{name}.wgsl");
    }
    println!("cargo::rerun-if-env-changed=SLANGC");
    if !matches!(
        env::var("CARGO_CFG_TARGET_OS")?.as_str(),
        "windows" | "linux"
    ) {
        return Ok(());
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR is missing")?);
    if let Some(compiler) = env::var_os("SLANGC") {
        if Path::new(&compiler).is_file() {
            println!("cargo::rerun-if-changed={}", Path::new(&compiler).display());
        }
        for (name, _) in shaders {
            let status = Command::new(&compiler)
                .arg(format!("../zeph-rhi/src/{name}.slang"))
                .args([
                    "-target",
                    "spirv",
                    "-profile",
                    "spirv_1_5",
                    "-entry",
                    "vs_main",
                    "-entry",
                    "fs_main",
                    "-fvk-use-entrypoint-name",
                    "-fvk-invert-y",
                    "-o",
                ])
                .arg(output.join(format!("{name}.spv")))
                .status()?;
            if !status.success() {
                return Err(format!("Slang compilation for {name} failed with {status}").into());
            }
        }
    }
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    );
    let wgsl = if env::var_os("SLANGC").is_some() {
        &[][..]
    } else {
        &shaders[..]
    };
    for &(name, source) in wgsl.iter().chain(&lighting) {
        let shader = naga::front::wgsl::parse_str(source)?;
        let info = validator.validate(&shader)?;
        let words = naga::back::spv::write_vec(&shader, &info, &Default::default(), None)?;
        let bytes: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        fs::write(output.join(format!("{name}.spv")), bytes)?;
    }
    Ok(())
}
