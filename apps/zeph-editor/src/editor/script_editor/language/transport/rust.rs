use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use super::{LanguageId, Server};

const OVERRIDE: &str = "ZEPH_RUST_ANALYZER";
const TARGET: &str = "wasm32-unknown-unknown";
const ANALYZER: &str = if cfg!(windows) {
    "rust-analyzer.exe"
} else {
    "rust-analyzer"
};

fn bundled() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?;
    let candidate = path.parent()?.join("rust-tools").join(ANALYZER);
    candidate.is_file().then_some(candidate)
}

pub(in super::super) fn rust_available() -> bool {
    std::env::var_os(OVERRIDE).is_some() || bundled().is_some()
}

fn analyzer() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os(OVERRIDE).map(PathBuf::from) {
        ensure!(
            path.is_absolute() && path.is_file(),
            "{OVERRIDE} must point to a rust-analyzer executable"
        );
        return Ok(path);
    }
    if let Some(path) = bundled() {
        return Ok(path);
    }
    on_path(ANALYZER).context("Install rust-analyzer with rustup component add rust-analyzer")
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .filter(|path| path.is_absolute())
            .map(|path| path.join(name))
            .find(|path| path.is_file())
    })
}

fn local_sysroot(neutral_dir: &Path, cancelled: &AtomicBool) -> Option<PathBuf> {
    let compiler = on_path(if cfg!(windows) { "rustc.exe" } else { "rustc" })?;
    let mut command = Command::new(compiler);
    command
        .args(["--print", "sysroot"])
        .current_dir(neutral_dir)
        .env("RUSTUP_AUTO_INSTALL", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if !cancelled.load(Ordering::Relaxed) && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut output = String::new();
    child
        .stdout
        .take()?
        .take(32768)
        .read_to_string(&mut output)
        .ok()?;
    let path = PathBuf::from(output.trim());
    path.is_absolute().then_some(path)
}

fn configuration(sysroot: Option<&Path>) -> Value {
    let mut project = json!({
        "crates": [{
            "root_module": "src/lib.rs",
            "edition": "2024",
            "target": TARGET,
            "deps": [],
            "is_workspace_member": true
        }]
    });
    if let Some(sysroot) = sysroot {
        let library = sysroot.join("lib/rustlib/src/rust/library");
        let core = library.join("core/src/lib.rs");
        if core.is_file() {
            project["sysroot"] = json!(sysroot);
            project["sysroot_src"] = json!(library);
            project["sysroot_project"] = json!({
                "crates": [{
                    "display_name": "core",
                    "root_module": core,
                    "edition": "2024",
                    "target": TARGET,
                    "deps": [],
                    "source": {"include_dirs": [library], "exclude_dirs": []},
                    "is_workspace_member": false
                }]
            });
        }
    }
    json!({
        "linkedProjects": [project],
        "checkOnSave": false,
        "cargo": {
            "target": TARGET,
            "buildScripts": {"enable": false}
        },
        "procMacro": {"enable": false},
        "completion": {"autoimport": {"enable": false}},
        "cachePriming": {"enable": false}
    })
}

impl Server {
    pub(in super::super) fn start_rust(root: &Path, cancelled: Arc<AtomicBool>) -> Result<Self> {
        let resources = tempfile::tempdir()?;
        let mut command = Command::new(analyzer()?);
        let sysroot = local_sysroot(resources.path(), &cancelled);
        ensure!(!cancelled.load(Ordering::Relaxed), "Rust Tools stopped");
        command
            .current_dir(resources.path())
            .env("RUSTUP_AUTO_INSTALL", "0");
        Self::launch(
            command,
            root,
            LanguageId::Rust,
            configuration(sysroot.as_deref()),
            resources,
            cancelled,
        )
        .context("Rust Tools could not start. Install the rust-analyzer component or set ZEPH_RUST_ANALYZER to a working executable")
    }
}
