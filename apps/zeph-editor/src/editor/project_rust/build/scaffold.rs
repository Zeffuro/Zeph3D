use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use super::{directory, regular_file};

const SOURCE_DIRECTORY: &str = "source/rust";
const ENTRY: &str = "src/lib.rs";
const MAX_NAME: usize = 40;
pub(in super::super) const SOURCE: &str = r#"#![no_std]

#[link(wasm_import_module = "zeph_v1")]
unsafe extern "C" {
    fn position(actor: i32, axis: i32) -> f32;
    fn move_actor(actor: i32, x: f32, y: f32, z: f32);
}

#[unsafe(no_mangle)]
pub extern "C" fn abi_version() -> i32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn update(tick: u64) {
    const SELF_ACTOR: i32 = 1;
    let direction = if tick % 120 < 60 { 1.0 } else { -1.0 };
    unsafe {
        let x = position(SELF_ACTOR, 0) + direction * 0.02;
        let y = position(SELF_ACTOR, 1);
        let z = position(SELF_ACTOR, 2);
        move_actor(SELF_ACTOR, x.clamp(-100.0, 100.0), y, z);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}
"#;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in super::super) struct ModuleName(String);

impl ModuleName {
    pub fn parse(name: &str) -> Result<Self> {
        let mut bytes = name.bytes();
        ensure!(
            name.len() <= MAX_NAME
                && bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
                && bytes
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'),
            "Use 1–{MAX_NAME} lowercase letters, digits or underscores, starting with a letter"
        );
        ensure!(
            !(matches!(name, "con" | "prn" | "aux" | "nul")
                || name.len() == 4
                    && (name.starts_with("com") || name.starts_with("lpt"))
                    && name.as_bytes()[3].is_ascii_digit()),
            "'{name}' is a reserved device name"
        );
        Ok(Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn source_path(&self, root: &Path) -> PathBuf {
        root.join(SOURCE_DIRECTORY).join(&self.0).join(ENTRY)
    }
}

pub(in super::super) fn scaffold(root: &Path, name: &ModuleName) -> Result<PathBuf> {
    scaffold_source(root, name, SOURCE)
}

pub(in super::super) fn scaffold_source(
    root: &Path,
    name: &ModuleName,
    source: &str,
) -> Result<PathBuf> {
    ensure!(
        source.len() <= zeph_asset::MAX_SCRIPT_SOURCE_BYTES && !source.contains('\0'),
        "Expected Rust source within 64 KiB without NUL bytes"
    );
    let root = root
        .canonicalize()
        .context("Locate the project directory")?;
    let modules = modules_directory(&root, true)?;
    let crate_dir = modules.join(name.as_str());
    let stage = tempfile::Builder::new()
        .prefix(".zeph-rust-")
        .tempdir_in(&modules)
        .context("Prepare the new Rust module")?;
    fs::create_dir(stage.path().join("src"))?;
    fs::write(stage.path().join("Cargo.toml"), manifest(name))?;
    fs::write(stage.path().join("Cargo.lock"), lock(name))?;
    fs::write(stage.path().join(ENTRY), source)?;
    zeph_fs::install_directory(stage.path(), &crate_dir)
        .with_context(|| format!("Create Rust module {}", crate_dir.display()))?;
    let _ = stage.keep();
    Ok(name.source_path(&root))
}

pub(in super::super) fn require_source(root: &Path, name: &ModuleName) -> Result<PathBuf> {
    let root = root
        .canonicalize()
        .context("Locate the project directory")?;
    let crate_dir = modules_directory(&root, false)?.join(name.as_str());
    directory(&crate_dir, false)?;
    directory(&crate_dir.join("src"), false)?;
    let source = name.source_path(&root);
    regular_file(&source).with_context(|| format!("Read Rust source {}", source.display()))?;
    Ok(source)
}

pub(super) fn require_crate(crate_dir: &Path, name: &ModuleName) -> Result<PathBuf> {
    let manifest_path = crate_dir.join("Cargo.toml");
    check_generated(&manifest_path, &manifest(name))?;
    check_generated(&crate_dir.join("Cargo.lock"), &lock(name))?;
    Ok(manifest_path)
}

fn modules_directory(root: &Path, create: bool) -> Result<PathBuf> {
    directory(&root.join("source"), create)?;
    directory(&root.join(SOURCE_DIRECTORY), create)
}

fn check_generated(path: &Path, expected: &str) -> Result<()> {
    let mut text = String::new();
    regular_file(path)
        .with_context(|| format!("Read {}", path.display()))?
        .take(2 * expected.len() as u64 + 1)
        .read_to_string(&mut text)?;
    ensure!(
        text.replace("\r\n", "\n") == expected,
        "Restore the generated {} to build this Rust module",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    Ok(())
}

fn manifest(name: &ModuleName) -> String {
    format!(
        "[workspace]\n\
         \n[package]\n\
         name = {:?}\n\
         version = \"0.1.0\"\n\
         edition = \"2024\"\n\
         publish = false\n\
         build = false\n\
         \n[lib]\n\
         path = \"src/lib.rs\"\n\
         crate-type = [\"cdylib\"]\n\
         \n[profile.release]\n\
         opt-level = \"s\"\n\
         panic = \"abort\"\n\
         strip = true\n",
        name.as_str()
    )
}

fn lock(name: &ModuleName) -> String {
    format!(
        "# This file is automatically @generated by Cargo.\n\
         # It is not intended for manual editing.\n\
         version = 4\n\
         \n[[package]]\n\
         name = {:?}\n\
         version = \"0.1.0\"\n",
        name.as_str()
    )
}
