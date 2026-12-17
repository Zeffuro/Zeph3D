use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    fs::{File, OpenOptions},
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;

use super::{source_path, sources};

mod diagnostics;
mod process;
mod scaffold;

pub(in crate::editor) use diagnostics::Diagnostic;
use diagnostics::Messages;
pub(super) use scaffold::{ModuleName, SOURCE, require_source, scaffold, scaffold_source};

const TARGET: &str = "wasm32-unknown-unknown";
const BUILD_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_BUILD_LOG: u64 = 2 * 1024 * 1024;
const LOG_TAIL: u64 = 64 * 1024;
static BUILDING: AtomicBool = AtomicBool::new(false);

pub(super) struct BuildReport {
    pub result: Result<Candidate>,
    pub log: String,
    pub diagnostics: Vec<Diagnostic>,
}

pub(super) struct Candidate {
    pub wasm: Vec<u8>,
    source: SourceSnapshot,
}

impl Candidate {
    pub fn verify_source(&self, root: &Path, id: &AssetId) -> Result<()> {
        self.source.verify(root, id)
    }
}

#[derive(PartialEq)]
struct SourceSnapshot {
    entry: FileSnapshot,
    siblings: Vec<(PathBuf, blake3::Hash, SystemTime)>,
}

impl SourceSnapshot {
    fn read(root: &Path, id: &AssetId) -> Result<Self> {
        let source = source_path(root, id)?;
        let src = source.parent().expect("source directory");
        let entry = FileSnapshot::read(&source)?;
        let siblings = sources::list_for_build(root, id)?
            .into_iter()
            .map(|relative| {
                let FileSnapshot { text, modified } = FileSnapshot::read(&src.join(&relative))?;
                Ok((relative, blake3::hash(text.as_bytes()), modified))
            })
            .collect::<Result<_>>()?;
        Ok(Self { entry, siblings })
    }

    fn verify(&self, root: &Path, id: &AssetId) -> Result<()> {
        const CHANGED: &str =
            "Rust source changed during the build. Build again to apply the new source.";
        ensure!(Self::read(root, id).context(CHANGED)? == *self, "{CHANGED}");
        Ok(())
    }
}

#[derive(PartialEq)]
struct FileSnapshot {
    text: String,
    modified: SystemTime,
}

impl FileSnapshot {
    fn read(path: &Path) -> Result<Self> {
        Self::read_file(path).with_context(|| format!("Read Rust source {}", path.display()))
    }

    fn read_file(path: &Path) -> Result<Self> {
        let file = regular_file(path)?;
        let modified = file.metadata()?.modified()?;
        let max = zeph_asset::MAX_SCRIPT_SOURCE_BYTES;
        let mut bytes = Vec::new();
        (&file).take(max as u64 + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= max,
            "Rust source exceeds the {max}-byte limit"
        );
        ensure!(!bytes.contains(&0), "Rust source contains a NUL byte");
        ensure!(
            file.metadata()?.modified()? == modified,
            "Rust source changed while it was being read. Build again."
        );
        Ok(Self {
            text: String::from_utf8(bytes).context("Rust source must be UTF-8")?,
            modified,
        })
    }
}

pub(super) struct BuildJob {
    cancelled: Arc<AtomicBool>,
    reports: Receiver<BuildReport>,
}

impl BuildJob {
    pub fn start(
        root: &Path,
        state_dir: &Path,
        name: ModuleName,
        incremental: bool,
    ) -> Result<Self> {
        ensure!(
            state_dir.is_absolute(),
            "The editor state directory must be absolute"
        );
        ensure!(
            BUILDING
                .compare_exchange(false, true, Relaxed, Relaxed)
                .is_ok(),
            "A Rust build is still finishing"
        );
        let slot = BuildSlot;
        let root = root.to_path_buf();
        let state_dir = state_dir.to_path_buf();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let (send, reports) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("zeph-project-rust".into())
            .spawn(move || {
                let mut messages = Messages::default();
                let result = build(
                    &root,
                    &state_dir,
                    &name,
                    incremental,
                    &worker_cancelled,
                    &mut messages,
                );
                drop(slot);
                let _ = send.send(BuildReport {
                    result,
                    log: messages.log,
                    diagnostics: messages.diagnostics,
                });
            })?;
        Ok(Self { cancelled, reports })
    }

    pub fn poll(&self) -> Option<BuildReport> {
        match self.reports.try_recv() {
            Ok(mut report) => {
                if self.cancelled.load(Relaxed) {
                    report.result = Err(anyhow::anyhow!("Rust build cancelled"));
                    report.diagnostics.clear();
                }
                Some(report)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(BuildReport {
                result: Err(anyhow::anyhow!(
                    "The Rust build worker stopped unexpectedly"
                )),
                log: String::new(),
                diagnostics: Vec::new(),
            }),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }
}

impl Drop for BuildJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct BuildSlot;

impl Drop for BuildSlot {
    fn drop(&mut self) {
        BUILDING.store(false, Relaxed);
    }
}

fn build(
    root: &Path,
    state_dir: &Path,
    name: &ModuleName,
    incremental: bool,
    cancelled: &AtomicBool,
    messages: &mut Messages,
) -> Result<Candidate> {
    let root = root
        .canonicalize()
        .context("Locate the project directory")?;
    let source = require_source(&root, name)?;
    let crate_dir = source
        .parent()
        .and_then(Path::parent)
        .expect("crate directory");
    let manifest = scaffold::require_crate(crate_dir, name)?;
    let id = AssetId::parse(format!("plugin/{}", name.as_str()))?;
    let snapshot = SourceSnapshot::read(&root, &id)?;
    let cache = project_cache(state_dir, &root)?;
    let _lock = lock_cache(&cache)?;
    let cargo_home = directory(&cache.join("cargo-home"), true)?;
    let targets = directory(&cache.join("target"), true)?;
    let artifact = targets
        .join(TARGET)
        .join("release")
        .join(format!("{}.wasm", name.as_str()));
    let (cargo, tool_path) = cargo_executable(&root, env::var_os("PATH").as_deref())?;
    messages.log = format!(
        "Cargo: {}\nManifest: {}\nTarget: {TARGET}\nIncremental: {incremental}\n",
        cargo.display(),
        manifest.display()
    );
    let mut capture = tempfile::tempfile_in(&cache).context("Create Cargo output capture")?;
    let mut compiler = tempfile::tempfile_in(&cache).context("Create compiler output capture")?;
    let mut command = cargo_command(
        &cargo,
        &cache,
        &manifest,
        &cargo_home,
        &targets,
        incremental,
    );
    command
        .env("PATH", tool_path)
        .stdout(Stdio::from(compiler.try_clone()?))
        .stderr(Stdio::from(capture.try_clone()?));
    let result = run(&mut command, &capture, &compiler, cancelled);
    match read_log(&mut capture) {
        Ok(text) => messages.log.push_str(&text),
        Err(error) => messages
            .log
            .push_str(&format!("Read Cargo output: {error:#}")),
    }
    let verified = snapshot.verify(&root, &id);
    let navigation = (verified.is_ok() && !cancelled.load(Relaxed)).then_some(&snapshot);
    let output = compiler
        .rewind()
        .and_then(|()| messages.append_compiler_output(&mut compiler, navigation));
    if let Err(error) = output {
        messages
            .log
            .push_str(&format!("Read compiler output: {error:#}"));
    }
    let status = result?;
    ensure!(!cancelled.load(Relaxed), "Rust build cancelled");
    verified?;
    if !status.success() {
        messages
            .log
            .push_str(&format!("\nCargo failed ({status}).\n"));
        anyhow::bail!("{}", messages.failure_summary());
    }
    let wasm = read_artifact(&targets, &artifact)?;
    let wasm = zeph_render::pack_rust_script_properties(&snapshot.entry.text, &wasm)?;
    Ok(Candidate {
        wasm,
        source: snapshot,
    })
}

fn cargo_executable(root: &Path, search: Option<&OsStr>) -> Result<(PathBuf, OsString)> {
    const UNAVAILABLE: &str = "Cargo is unavailable. Install Rust and add Cargo to PATH.";
    let search = search.context(UNAVAILABLE)?;
    let executable = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    let mut tool_path = Vec::new();
    let mut cargo = None;
    for entry in env::split_paths(search).filter(|entry| entry.is_absolute()) {
        let Ok(absolute) = entry.canonicalize() else {
            continue;
        };
        if absolute.starts_with(root) {
            continue;
        }
        let candidate = absolute.join(executable);
        if cargo.is_none()
            && candidate
                .canonicalize()
                .is_ok_and(|path| !path.starts_with(root) && path.is_file())
        {
            cargo = Some(candidate);
        }
        tool_path.push(entry);
    }
    Ok((cargo.context(UNAVAILABLE)?, env::join_paths(tool_path)?))
}

fn cargo_command(
    cargo: &Path,
    cache: &Path,
    manifest: &Path,
    cargo_home: &Path,
    targets: &Path,
    incremental: bool,
) -> Command {
    // Cargo resolves config from its working directory, independently of --manifest-path.
    let mut command = Command::new(cargo);
    for (name, _) in env::vars_os() {
        let key = name.to_string_lossy().to_ascii_uppercase();
        if key.starts_with("CARGO_")
            || key.starts_with("RUSTC")
            || matches!(
                key.as_str(),
                "RUSTFLAGS" | "RUSTDOCFLAGS" | "RUSTDOC" | "RUSTUP_TOOLCHAIN"
            )
        {
            command.env_remove(name);
        }
    }
    command
        .current_dir(cache)
        .env("CARGO_HOME", cargo_home)
        .env("CARGO_INCREMENTAL", if incremental { "1" } else { "0" })
        .env("RUSTUP_AUTO_INSTALL", "0")
        .args([
            "build",
            "--locked",
            "--offline",
            "--release",
            "--lib",
            "--message-format=json",
            "--color",
            "never",
            "--target",
            TARGET,
            "--manifest-path",
        ])
        .arg(manifest)
        .arg("--target-dir")
        .arg(targets)
        .stdin(Stdio::null());
    command
}

fn run(
    command: &mut Command,
    capture: &File,
    compiler: &File,
    cancelled: &AtomicBool,
) -> Result<ExitStatus> {
    ensure!(!cancelled.load(Relaxed), "Rust build cancelled");
    let mut child = process::CargoChild::spawn(command).context("Launch Cargo")?;
    let start = Instant::now();
    loop {
        let status = child.try_wait()?;
        ensure!(!cancelled.load(Relaxed), "Rust build cancelled");
        ensure!(
            start.elapsed() < BUILD_TIMEOUT,
            "Rust build timed out after 120 seconds"
        );
        ensure!(
            capture
                .metadata()?
                .len()
                .saturating_add(compiler.metadata()?.len())
                <= MAX_BUILD_LOG,
            "Cargo exceeded its output limit"
        );
        if let Some(status) = status {
            return Ok(status);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn read_log(file: &mut File) -> Result<String> {
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL)))?;
    let mut bytes = Vec::new();
    file.take(LOG_TAIL).read_to_end(&mut bytes)?;
    let prefix = if len > LOG_TAIL {
        "[Earlier Cargo output omitted]\n"
    } else {
        ""
    };
    Ok(format!("{prefix}{}", String::from_utf8_lossy(&bytes)))
}

fn read_artifact(targets: &Path, artifact: &Path) -> Result<Vec<u8>> {
    directory(&targets.join(TARGET), false)?;
    directory(&targets.join(TARGET).join("release"), false)?;
    let file = regular_file(artifact).context("Locate the built Wasm module")?;
    let max = zeph_asset::MAX_WASM_PLUGIN_BYTES;
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= max,
        "Built Wasm exceeds the {max}-byte asset limit"
    );
    ensure!(
        bytes.starts_with(b"\0asm\x01\0\0\0"),
        "Cargo produced an invalid core Wasm module"
    );
    Ok(bytes)
}

fn project_cache(state_dir: &Path, root: &Path) -> Result<PathBuf> {
    let outside = |path: &Path| {
        ensure!(
            !path.starts_with(root),
            "The Rust build state must be outside the project"
        );
        Ok(())
    };
    for ancestor in state_dir.ancestors() {
        match ancestor.canonicalize() {
            Ok(path) => {
                outside(&path)?;
                break;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Locate the editor state directory"),
        }
    }
    fs::create_dir_all(state_dir).context("Create the editor state directory")?;
    let state_dir = state_dir.canonicalize()?;
    outside(&state_dir)?;
    let caches = directory(&state_dir.join("project-rust"), true)?;
    let key = blake3::hash(root.as_os_str().as_encoded_bytes()).to_hex();
    directory(&caches.join(key.as_str()), true)
}

fn lock_cache(cache: &Path) -> Result<File> {
    let path = cache.join("build.lock");
    let open = |create| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(create)
            .open(&path)
    };
    let file = match open(true) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            regular_file(&path)?;
            open(false)?
        }
        Err(error) => return Err(error).context("Open the Rust build cache lock"),
    };
    file.try_lock()
        .context("This project's Rust build cache is busy")?;
    Ok(file)
}

fn directory(path: &Path, create: bool) -> Result<PathBuf> {
    if create {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).with_context(|| format!("Create {}", path.display())),
        }
    }
    let metadata = path
        .symlink_metadata()
        .with_context(|| format!("Read {}", path.display()))?;
    ensure!(
        metadata.is_dir() && path.canonicalize()? == path,
        "{} must be a regular directory",
        path.display()
    );
    Ok(path.to_path_buf())
}

fn regular_file(path: &Path) -> Result<File> {
    ensure!(
        path.symlink_metadata()?.is_file() && path.canonicalize()? == path,
        "{} must be a regular file",
        path.display()
    );
    Ok(File::open(path)?)
}

#[cfg(test)]
mod tests;
