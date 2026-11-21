use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Write},
    path::{self, Path},
    process::Command,
};

use anyhow::{Context, Result, ensure};

use crate::{
    generate, reflection,
    spec::{EntryPoint, Shader},
};

const REFLECTION: &str = "reflection.json";
const BINDINGS: &str = "bindings.rs";
const SLOTS: &str = "binding_slots.rs";

pub fn shader(compiler: &Path, manifest: &Path, output: &Path) -> Result<()> {
    let compiler = path::absolute(compiler).context("resolve Slang compiler path")?;
    ensure!(
        compiler.is_file(),
        "Slang compiler {} is not a file",
        compiler.display()
    );
    let manifest = manifest
        .canonicalize()
        .with_context(|| format!("find manifest {}", manifest.display()))?;
    let spec = Shader::read(&read_limited(&manifest, 256 * 1024)?)?;
    let root = manifest
        .parent()
        .context("shader manifest has no directory")?;
    let source = root
        .join(&spec.source)
        .canonicalize()
        .with_context(|| format!("find shader {}", spec.source.display()))?;
    ensure!(
        source.starts_with(root) && source.is_file(),
        "shader source must resolve to a file within the manifest directory"
    );

    let output_name = output.file_name().context("output must name a directory")?;
    let output = path::absolute(output).context("resolve output directory")?;
    let parent = output.parent().context("output directory has no parent")?;
    let stage = tempfile::Builder::new()
        .prefix(".zeph-shaderc-")
        .tempdir_in(parent)
        .context("create shader staging directory")?;
    let mut reflected = BTreeMap::new();
    let mut artifacts = vec![
        BINDINGS.to_string(),
        REFLECTION.to_string(),
        SLOTS.to_string(),
    ];
    for entry in &spec.entry_points {
        let compiled = format!("{}.spv", entry.name);
        let spv_path = stage.path().join(&compiled);
        let reflection_path = stage.path().join(REFLECTION);
        invoke(&compiler, &source, entry, &spv_path, &reflection_path)?;
        let spv = read_limited(&spv_path, 16 * 1024 * 1024)?;
        ensure!(
            spv.len() >= 20 && spv.len().is_multiple_of(4) && spv.starts_with(&[3, 2, 35, 7]),
            "invalid SPIR-V output for {}",
            entry.name
        );
        let raw = read_limited(&reflection_path, 4 * 1024 * 1024)?;
        let layout = reflection::validate(&raw, entry, &spec.bindings)
            .with_context(|| format!("layout for {}", entry.name))?;
        reflected.insert(entry.name.as_str(), layout);
        artifacts.push(compiled);
    }

    fs::write(stage.path().join(BINDINGS), generate::rust(&spec)?)
        .context("stage Rust bindings")?;
    fs::write(stage.path().join(SLOTS), generate::slots(&spec)?)
        .context("stage Rust binding slots")?;
    let mut json = serde_json::to_string_pretty(&reflected)?;
    json.push('\n');
    fs::write(stage.path().join(REFLECTION), json).context("stage combined reflection")?;

    let installed = tempfile::Builder::new()
        .prefix(output_name)
        .rand_bytes(0)
        .tempdir_in(parent)
        .with_context(|| format!("create new output directory {}", output.display()))?;
    for artifact in artifacts {
        fs::copy(
            stage.path().join(&artifact),
            installed.path().join(&artifact),
        )
        .with_context(|| format!("install {artifact}"))?;
    }
    let _ = installed.keep();
    Ok(())
}

fn invoke(
    compiler: &Path,
    source: &Path,
    entry: &EntryPoint,
    spirv: &Path,
    reflection: &Path,
) -> Result<()> {
    let output = Command::new(compiler)
        .arg(source)
        .args([
            "-target",
            "spirv",
            "-profile",
            "spirv_1_3",
            "-emit-spirv-directly",
            "-fvk-use-entrypoint-name",
            "-preserve-params",
        ])
        .args(["-entry", &entry.name, "-stage", entry.stage.as_str(), "-o"])
        .arg(spirv)
        .arg("-reflection-json")
        .arg(reflection)
        .output()
        .with_context(|| format!("launch Slang compiler {}", compiler.display()))?;
    io::stdout().write_all(&output.stdout)?;
    io::stderr().write_all(&output.stderr)?;
    ensure!(
        output.status.success(),
        "Slang failed compiling {} ({})",
        entry.name,
        output.status
    );
    Ok(())
}

fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= max,
        "invalid file or size limit exceeded at {}",
        path.display()
    );
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("read {}", path.display()))?;
    ensure!(
        bytes.len() as u64 <= max,
        "size limit exceeded at {}",
        path.display()
    );
    Ok(bytes)
}
