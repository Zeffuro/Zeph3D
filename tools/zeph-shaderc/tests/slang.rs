use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use anyhow::{Context, Result};

const MANIFEST: &str = include_str!("fixtures/textured.json");
const SOURCE: &str = include_str!("fixtures/textured.slang");

#[test]
#[ignore = "requires Slang with reflection schema 1.1 at SLANGC"]
fn compiles_reflects_generates_and_rejects_real_layout_changes() -> Result<()> {
    let compiler =
        PathBuf::from(std::env::var_os("SLANGC").context("set SLANGC to the Slang compiler path")?);
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let manifest = root.join("textured.json");
    let source = root.join("textured.slang");
    fs::write(&manifest, MANIFEST)?;
    fs::write(&source, SOURCE)?;

    let first = root.join("first output");
    assert_success(run(&compiler, &manifest, &first, true)?);
    let second = root.join("second output");
    assert_success(run(&compiler, &manifest, &second, false)?);
    for artifact in [
        "bindings.rs",
        "binding_slots.rs",
        "reflection.json",
        "vertex_main.spv",
        "fragment_main.spv",
    ] {
        assert_eq!(
            fs::read(first.join(artifact))?,
            fs::read(second.join(artifact))?,
            "{artifact}"
        );
    }

    let consumer = root.join("consumer.rs");
    fs::write(
        &consumer,
        r#"
#[allow(dead_code)]
mod shader { include!("first output/bindings.rs"); }

fn main() {
    use shader::*;
    assert_eq!(BINDINGS.len(), 3);
    assert_eq!((BINDINGS[0].name, BINDINGS[0].set, BINDINGS[0].binding, BINDINGS[0].kind),
        ("albedo", 1, 0, BindingKind::SampledTexture2dFloat4));
    assert_eq!((BINDINGS[1].name, BINDINGS[1].set, BINDINGS[1].binding, BINDINGS[1].kind),
        ("albedo_sampler", 1, 1, BindingKind::Sampler));
    assert_eq!((BINDINGS[2].name, BINDINGS[2].set, BINDINGS[2].binding, BINDINGS[2].kind),
        ("material", 1, 2, BindingKind::UniformBuffer));
    let uniform = BINDINGS[2].uniform.unwrap();
    assert_eq!((uniform.size, uniform.alignment), (32, 16));
    assert_eq!(uniform.fields.iter().map(|f| (f.name, f.ty, f.offset, f.size)).collect::<Vec<_>>(),
        [("tint", FieldType::Float4, 0, 16), ("uv_scale", FieldType::Float2, 16, 8),
         ("uv_bias", FieldType::Float2, 24, 8)]);
    assert_eq!(ENTRY_POINTS.len(), 2);
    assert_eq!((ENTRY_POINTS[0].name, ENTRY_POINTS[0].stage), ("fragment_main", Stage::Fragment));
    assert_eq!((ENTRY_POINTS[1].name, ENTRY_POINTS[1].stage), ("vertex_main", Stage::Vertex));
    for entry in ENTRY_POINTS {
        assert_eq!(&entry.spirv[..4], &[3, 2, 35, 7]);
    }
}
"#,
    )?;
    let executable = root.join(format!("consumer{}", std::env::consts::EXE_SUFFIX));
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    assert_success(
        Command::new(rustc)
            .args(["--edition=2024", "-Dwarnings"])
            .arg(&consumer)
            .arg("-o")
            .arg(&executable)
            .output()?,
    );
    assert_success(Command::new(&executable).output()?);

    for (mutation, expected) in [
        (
            SOURCE.replace("vk::binding(1, 1)", "vk::binding(3, 1)"),
            "expected set 1 binding 1, reflected set 1 binding 3",
        ),
        (
            SOURCE
                .replace(
                    "Texture2D<float4> albedo;",
                    "Texture2DArray<float4> albedo;",
                )
                .replace(
                    "albedo.Sample(albedo_sampler, uv)",
                    "albedo.Sample(albedo_sampler, float3(uv, 0))",
                ),
            "expected SampledTexture2dFloat4",
        ),
        (
            SOURCE.replace("\r\n", "\n").replace(
                "float2 uv_scale;\n    float2 uv_bias;",
                "float2 uv_bias;\n    float2 uv_scale;",
            ),
            "uniform field \"uv_scale\" expected Float2 at 16",
        ),
    ] {
        fs::write(&source, mutation)?;
        let failed = root.join("invalid output");
        let result = run(&compiler, &manifest, &failed, true)?;
        assert!(!result.status.success());
        let diagnostics = String::from_utf8_lossy(&result.stderr);
        assert!(diagnostics.contains(expected), "{diagnostics}");
        assert!(!failed.exists());
    }
    Ok(())
}

fn run(compiler: &Path, manifest: &Path, output: &Path, flag: bool) -> Result<Output> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zeph-shaderc"));
    if flag {
        command.arg("--slangc").arg(compiler);
    } else {
        command.env("SLANGC", compiler);
    }
    Ok(command.arg(manifest).arg(output).output()?)
}

fn assert_success(output: Output) {
    assert!(
        output.status.success(),
        "{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}
