use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File, Metadata},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use zeph_asset::{
    Asset, AssetId, AssetKind, ContentHash, CookedAssetDir, DependencyKind, EnvironmentMap,
    FontAsset, MAX_FILE_BYTES, Mesh, MeshMaterials, RuntimeAssetDir, SkinAsset, Texture,
    open_cue_wave, open_wave, read_file, runtime_relative_path,
};
use zeph_fs::install_directory as install;
use zeph_render::{Project, project_manifest_path, read_runtime_ui_asset_in};

const MANIFEST: &str = "project.json";
const ASSETS: &str = "assets";
const PACKAGE_RECEIPT: &str = ".zeph-export-receipt.json";
const COPY_CHUNK: usize = 128 * 1024;

mod executable;
mod font_notices;
mod native_runner;
mod nvidia;
mod output_directory;
mod receipt;
mod replacement;
mod resume;
mod verify;
#[cfg(windows)]
mod windows_icon;
pub use executable::{MachArchitectures, PlayerHeader, inspect_player_header};
pub use native_runner::{
    NativeReceipt, NativeReview, NativeRunnerInfo, ReceiptTimestamp, check_native,
};
pub use nvidia::{NvidiaExport, NvidiaReceipt};
pub use output_directory::existing_output_directory;
use output_directory::is_link;
pub use receipt::{ContentFile, Delivery, Evidence, Target, Validation};
use replacement::ExistingPackage;

pub struct Request<'a> {
    pub project_root: &'a Path,
    /// The exact manifest bytes to validate and package.
    pub manifest: &'a [u8],
    pub player: &'a Path,
    pub mode: Mode<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode<'a> {
    Preflight,
    Export { output: &'a Path, verify: bool },
    Replace { output: &'a Path, verify: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Prepare,
    Stage,
    Validate,
    Verify,
    /// Final cancellation point before atomic installation.
    Install,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Progress {
    pub phase: Phase,
    pub completed_files: usize,
    pub staged_bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Receipt {
    pub output: Option<PathBuf>,
    pub player: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_output: Option<PathBuf>,
    pub files: usize,
    pub bytes: u64,
    pub checked_player: bool,
    pub manifest_hash: String,
    pub evidence: Evidence,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_runner: Option<Box<NativeRunnerInfo>>,
    #[serde(skip_serializing_if = "NvidiaReceipt::is_omitted")]
    pub nvidia: NvidiaReceipt,
}

pub fn pack(player: &Path, project: &Path, output: &Path) -> Result<()> {
    pack_to(player, project, output, false).map(drop)
}

pub fn replace(player: &Path, project: &Path, output: &Path) -> Result<Receipt> {
    pack_to(player, project, output, true)
}

fn pack_to(player: &Path, project: &Path, output: &Path, replace: bool) -> Result<Receipt> {
    pack_with_nvidia(player, project, output, replace, NvidiaExport::default())
}

pub fn pack_with_nvidia(
    player: &Path,
    project: &Path,
    output: &Path,
    replace: bool,
    nvidia: NvidiaExport<'_>,
) -> Result<Receipt> {
    let output = output_path(output, replace)?;
    let project = project_manifest_path(project);
    let project_root = parent_or_current(&project);
    let manifest_name = project
        .file_name()
        .context("project manifest has no filename")?;
    let project_root = project_root
        .canonicalize()
        .with_context(|| format!("find project directory {}", project_root.display()))?;
    let manifest = read_file(&project_file(&project_root, Path::new(manifest_name))?)?;
    execute_with_nvidia(
        Request {
            project_root: &project_root,
            manifest: &manifest,
            player,
            mode: if replace {
                Mode::Replace {
                    output: &output,
                    verify: true,
                }
            } else {
                Mode::Export {
                    output: &output,
                    verify: false,
                }
            },
        },
        nvidia,
        |_| Ok(()),
    )
}

pub fn execute(
    req: Request<'_>,
    on_progress: impl FnMut(Progress) -> Result<()>,
) -> Result<Receipt> {
    execute_with_nvidia(req, NvidiaExport::default(), on_progress)
}

/// Check destination constraints without creating staging files.
pub fn check_destination(project_root: &Path, output: &Path, replace: bool) -> Result<()> {
    check_delivery_destination(project_root, output, replace, Target::CurrentHost)
}

pub fn check_delivery_destination(
    project_root: &Path,
    output: &Path,
    replace: bool,
    target: Target,
) -> Result<()> {
    let output = output_path(output, replace)?;
    let project = project_directory(project_root)?;
    if replace {
        check_replacement_location(&project, &output)?;
        ExistingPackage::check_for(&output, target.player_name())
            .context("select an existing Zeph3D export")?;
    }
    Ok(())
}

pub fn execute_with_nvidia(
    req: Request<'_>,
    nvidia: NvidiaExport<'_>,
    on_progress: impl FnMut(Progress) -> Result<()>,
) -> Result<Receipt> {
    execute_delivery(req, nvidia, Delivery::default(), on_progress)
}

pub fn execute_delivery(
    req: Request<'_>,
    nvidia: NvidiaExport<'_>,
    delivery: Delivery<'_>,
    on_progress: impl FnMut(Progress) -> Result<()>,
) -> Result<Receipt> {
    if delivery.resume
        && let Mode::Export { output, verify } = req.mode
        && output.exists()
    {
        return resume::verify_existing(req, nvidia, delivery, output, verify, on_progress);
    }
    build_delivery(req, nvidia, delivery, Preparation::Stage, on_progress)
}

#[derive(Clone, Copy)]
enum Preparation {
    Stage,
    Resume { brand_player: bool },
}

fn build_delivery(
    req: Request<'_>,
    nvidia: NvidiaExport<'_>,
    delivery: Delivery<'_>,
    preparation: Preparation,
    mut on_progress: impl FnMut(Progress) -> Result<()>,
) -> Result<Receipt> {
    let started_at = SystemTime::now();
    let progress = Progress {
        phase: Phase::Prepare,
        completed_files: 0,
        staged_bytes: 0,
    };
    on_progress(progress)?;
    let (output, replacing, checked_player) = match req.mode {
        Mode::Preflight => (None, false, false),
        Mode::Export { output, verify } => (Some(output_path(output, false)?), false, verify),
        Mode::Replace { output, verify } => (Some(output_path(output, true)?), true, verify),
    };
    ensure!(
        delivery.target.local() || delivery.expected_player_hash.is_some(),
        "Cross-platform export requires a verified player artifact hash"
    );
    ensure!(
        delivery.target.local() || !checked_player,
        "A native runner is required to check this target player"
    );
    ensure!(
        delivery.target.local() || nvidia.policy == zeph_streamline::ExportPolicy::Omit,
        "Cross-platform package assembly requires the NVIDIA runtime to be omitted"
    );
    let project = project_directory(req.project_root)?;
    let previous = if let Some(path) = output.as_deref().filter(|_| replacing) {
        check_replacement_location(&project, path)?;
        Some(
            ExistingPackage::inspect_for(path, delivery.target.player_name())
                .context("select an existing Zeph3D export")?,
        )
    } else {
        None
    };
    ensure!(
        req.manifest.len() <= MAX_FILE_BYTES,
        "manifest exceeds the asset size limit"
    );
    let mut plan =
        Project::read_manifest_from(&project, req.manifest).context("validate project manifest")?;
    let icon = plan.branding().read_icon(&project)?;
    let manifest_hash = plan
        .scene_documents()
        .fingerprint(req.manifest)
        .to_hex()
        .to_string();
    let standalone_manifest = plan.export_manifest()?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".zeph-pack-");
    let scratch = match &output {
        Some(path) => builder.tempdir_in(parent_or_current(path)),
        None => builder.tempdir(),
    }
    .context("create package staging directory")?;
    let stage_root = if replacing {
        scratch.path().join("previous-package")
    } else {
        scratch.path().join(delivery.target.directory())
    };
    let fingerprint_only = matches!(preparation, Preparation::Resume { .. });
    let mut stage = Stage {
        root: &stage_root,
        fingerprint_only,
        progress,
        report: &mut on_progress,
        buffer: vec![0; COPY_CHUNK],
        content: Vec::new(),
    };
    stage.phase(Phase::Stage)?;
    stage
        .add(
            Path::new(MANIFEST),
            standalone_manifest.as_deref().unwrap_or(req.manifest),
        )
        .context("stage project manifest")?;
    if let Some(icon) = &icon {
        let path = plan
            .branding()
            .icon
            .as_deref()
            .expect("icon has a project path");
        stage
            .add(Path::new(path), icon.png.as_slice())
            .context("stage game icon")?;
    }
    let cooked_assets = CookedAssetDir::open(&project.join(ASSETS))?;
    let runtime_assets = RuntimeAssetDir::open(&project.join(ASSETS))?;
    export_scripts(&runtime_assets, &mut stage, plan.script_asset_ids())?;
    export_plugins(&runtime_assets, &mut stage, plan.plugin_asset_ids())?;
    for id in plan
        .project_shader_ids()
        .collect::<std::collections::BTreeSet<_>>()
    {
        stage.poll()?;
        let source = zeph_render::project_shaders::read_source(&runtime_assets, id)?;
        let relative = Path::new(ASSETS).join(runtime_relative_path(id)?);
        zeph_render::project_shaders::validate_source(&relative, &source)?;
        stage.add(&relative, source.as_bytes())?;
    }
    for id in plan.runtime_ui_source_ids() {
        stage.poll()?;
        let relative = Path::new(ASSETS).join(runtime_relative_path(id)?);
        let source = read_runtime_ui_asset_in(&runtime_assets, id)?;
        stage
            .copy(&relative, source.as_slice())
            .with_context(|| format!("stage runtime UI document {id}"))?;
    }
    if plan.runtime_ui_source_ids().next().is_some() {
        let staged_assets = RuntimeAssetDir::open(&stage.root.join(ASSETS))?;
        plan.load_runtime_ui_sources(&staged_assets)?;
    }
    let streams: BTreeSet<_> = plan.audio_asset_ids().collect();
    export_audio(&runtime_assets, &mut stage, streams.iter().copied(), false)?;
    let cues: BTreeSet<_> = plan
        .button_sound_asset_ids()
        .filter(|id| !streams.contains(id))
        .collect();
    export_audio(&runtime_assets, &mut stage, cues.into_iter(), true)?;
    let font_notices = export_assets(&cooked_assets, &mut stage, plan.cooked_asset_ids())?;
    stage.add(
        Path::new("Font Notices.txt"),
        font_notices.document().as_bytes(),
    )?;
    stage.poll()?;
    let (player, metadata) = open_player(req.player)?;
    let player_name = delivery.target.player_name();
    let staged_player = stage.root.join(player_name);
    let stage_player = output.is_some()
        || (matches!(preparation, Preparation::Resume { brand_player: true })
            && cfg!(windows)
            && delivery.target.local()
            && icon.is_some());
    let source_player_hash;
    if stage_player {
        let copied = stage
            .copy(Path::new(player_name), player)
            .context("copy player executable")?;
        ensure!(
            copied == metadata.len(),
            "player executable changed size during export"
        );
        source_player_hash = stage.content.last().expect("copied player").blake3.clone();
        #[cfg(windows)]
        if delivery.target.local()
            && let Some(icon) = &icon
        {
            windows_icon::replace(&staged_player, icon)
                .context("embed the game icon in the Windows executable")?;
            stage.progress.staged_bytes =
                stage.progress.staged_bytes - copied + fs::metadata(&staged_player)?.len();
            let entry = stage.content.last_mut().expect("copied player");
            entry.bytes = fs::metadata(&staged_player)?.len();
            entry.blake3 = file_hash(File::open(&staged_player)?)?;
        }
        fs::set_permissions(&staged_player, metadata.permissions())
            .context("preserve player permissions")?;
    } else {
        source_player_hash = file_hash(player)?;
    }
    if let Some(expected) = delivery.expected_player_hash {
        ensure!(
            source_player_hash.eq_ignore_ascii_case(expected),
            "Player artifact hash changed or does not match the profile"
        );
    }
    let bundled_player_hash = if stage_player {
        stage.content.last().expect("copied player").blake3.clone()
    } else {
        source_player_hash.clone()
    };
    let abi_player = if stage_player {
        &staged_player
    } else {
        req.player
    };
    let nvidia_policy = nvidia.policy;
    let nvidia = nvidia::stage(&mut stage, &plan, nvidia, abi_player)?;

    stage.phase(Phase::Validate)?;
    if !fingerprint_only {
        validate_standalone(stage.root)?;
    }
    stage.poll()?;
    if checked_player {
        stage.phase(Phase::Verify)?;
        verify::package(
            stage.root,
            std::process::Command::new(&staged_player),
            || stage.poll(),
        )?;
    }
    stage
        .content
        .sort_unstable_by(|left, right| left.path.cmp(&right.path));
    let profile = delivery.profile.unwrap_or(if checked_player {
        "checked"
    } else {
        "standalone"
    });
    let profile_blake3 = blake3::hash(&serde_json::to_vec(&(
        delivery.target.resolved(),
        profile,
        nvidia_policy,
    ))?)
    .to_hex()
    .to_string();
    let evidence = Evidence {
        version: 1,
        target: delivery.target.resolved(),
        build_host: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        player_source: PathBuf::from(req.player.file_name().unwrap_or_default()),
        player_source_blake3: source_player_hash,
        player_blake3: bundled_player_hash,
        source_player_hash_verified: delivery.expected_player_hash.is_some(),
        profile_blake3,
        validation: if checked_player {
            Validation::NativePlayerCheck
        } else if delivery.target.local() {
            Validation::Structural
        } else {
            Validation::RequiresNativeRunner
        },
        needs_executable_permission: cfg!(windows) && !delivery.target.local(),
        content: std::mem::take(&mut stage.content),
        started_at,
        validated_at: SystemTime::now(),
        resumed: false,
    };
    let Some(output) = output else {
        let prepared_bytes = if fingerprint_only {
            evidence.content.iter().map(|file| file.bytes).sum()
        } else {
            stage.progress.staged_bytes
        };
        return Ok(Receipt {
            output: None,
            player: None,
            previous_output: None,
            files: stage.progress.completed_files + usize::from(!stage_player),
            bytes: prepared_bytes + if stage_player { 0 } else { metadata.len() },
            checked_player: false,
            manifest_hash,
            evidence,
            native_runner: None,
            nvidia,
        });
    };
    let progress = stage.progress;
    let mut receipt = Receipt {
        player: Some(output.join(player_name)),
        output: Some(output.clone()),
        previous_output: replacing.then_some(stage_root.clone()),
        files: progress.completed_files,
        bytes: progress.staged_bytes,
        checked_player,
        manifest_hash,
        evidence,
        native_runner: None,
        nvidia,
    };
    let receipt_path = stage.root.join(PACKAGE_RECEIPT);
    let mut receipt_file = File::create_new(&receipt_path)?;
    serde_json::to_writer_pretty(
        &mut receipt_file,
        &receipt::PackageRecord {
            manifest_hash: &receipt.manifest_hash,
            files: receipt.files,
            bytes: receipt.bytes,
            evidence: &receipt.evidence,
        },
    )?;
    receipt_file.sync_all()?;
    drop(receipt_file);
    if receipt.evidence.validation == Validation::RequiresNativeRunner {
        receipt.native_runner = Some(Box::new(NativeRunnerInfo {
            assembly_blake3: file_hash(File::open(receipt_path)?)?,
            review: None,
        }));
    }
    stage.phase(Phase::Install)?;
    let installed = if let Some(previous) = previous {
        previous.verify_for(&output, player_name)?;
        verify::exchange(stage.root, &output, &scratch.path().join("exchange-spare"))
    } else {
        install(stage.root, &output)
    };
    installed.with_context(|| {
        if replacing {
            format!("atomically replace package at {}", output.display())
        } else {
            format!("install package at {}", output.display())
        }
    })?;
    if replacing {
        let _ = scratch.keep();
    }
    Ok(receipt)
}

fn parent_or_current(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn file_hash(reader: impl Read) -> Result<String> {
    Ok(blake3::Hasher::new()
        .update_reader(reader)?
        .finalize()
        .to_hex()
        .to_string())
}

fn project_directory(root: &Path) -> Result<PathBuf> {
    let project = root
        .canonicalize()
        .with_context(|| format!("find project directory {}", root.display()))?;
    ensure!(
        project.is_dir(),
        "project root {} must be a directory",
        project.display()
    );
    Ok(project)
}

fn check_replacement_location(project: &Path, output: &Path) -> Result<()> {
    ensure!(
        !project.starts_with(output),
        "replacement cannot contain the source project"
    );
    Ok(())
}

fn output_path(output: &Path, replace: bool) -> Result<PathBuf> {
    let name = output.file_name().context("output must name a directory")?;
    let parent = parent_or_current(output);
    let parent = parent
        .canonicalize()
        .with_context(|| format!("find output parent {}", parent.display()))?;
    ensure!(
        parent.is_dir(),
        "output parent {} must be a directory",
        parent.display()
    );
    let output = parent.join(name);
    if replace {
        return existing_output_directory(&output)?
            .with_context(|| format!("no existing package to replace at {}", output.display()));
    }
    match fs::symlink_metadata(&output) {
        Ok(_) => bail!("output {} already exists", output.display()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(output),
        Err(error) => Err(error).with_context(|| format!("inspect {}", output.display())),
    }
}

struct Stage<'a> {
    root: &'a Path,
    fingerprint_only: bool,
    progress: Progress,
    report: &'a mut dyn FnMut(Progress) -> Result<()>,
    buffer: Vec<u8>,
    content: Vec<ContentFile>,
}

impl Stage<'_> {
    fn phase(&mut self, phase: Phase) -> Result<()> {
        self.progress.phase = phase;
        self.poll()
    }

    fn poll(&mut self) -> Result<()> {
        (self.report)(self.progress)
    }

    fn add(&mut self, relative: &Path, source: impl Read) -> Result<u64> {
        self.transfer(relative, source, !self.fingerprint_only)
    }

    fn copy(&mut self, relative: &Path, source: impl Read) -> Result<u64> {
        self.transfer(relative, source, true)
    }

    fn transfer(&mut self, relative: &Path, mut source: impl Read, write: bool) -> Result<u64> {
        let mut output = if write {
            let destination = self.root.join(relative);
            fs::create_dir_all(destination.parent().expect("package path has a parent"))?;
            Some(File::create_new(&destination)?)
        } else {
            None
        };
        let mut copied = 0;
        let mut hash = blake3::Hasher::new();
        loop {
            let count = match source.read(&mut self.buffer) {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                result => result?,
            };
            if count == 0 {
                break;
            }
            if let Some(output) = &mut output {
                output.write_all(&self.buffer[..count])?;
                self.progress.staged_bytes += count as u64;
            }
            hash.update(&self.buffer[..count]);
            copied += count as u64;
            self.poll()?;
        }
        self.progress.completed_files += 1;
        self.content.push(ContentFile {
            path: relative
                .iter()
                .map(|name| name.to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
            bytes: copied,
            blake3: hash.finalize().to_hex().to_string(),
        });
        self.poll()?;
        Ok(copied)
    }
}

fn validate_standalone(root: &Path) -> Result<()> {
    Project::load(root)
        .and_then(|project| project.verify_script_property_assets())
        .context("validate standalone project")
}

fn project_file(root: &Path, relative: &Path) -> Result<PathBuf> {
    let path = root.join(relative);
    let resolved = path
        .canonicalize()
        .with_context(|| format!("find project file {}", path.display()))?;
    ensure!(
        resolved == path,
        "project file {} resolves to a different path",
        path.display()
    );
    ensure!(
        resolved.is_file(),
        "project input {} must be a regular file",
        resolved.display()
    );
    Ok(resolved)
}

fn export_assets<'a>(
    directory: &CookedAssetDir,
    stage: &mut Stage<'_>,
    ids: impl Iterator<Item = &'a AssetId>,
) -> Result<font_notices::FontNotices> {
    let mut pending: Vec<_> = ids.cloned().map(|id| (id, None)).collect();
    let mut exported = HashMap::new();
    let mut font_notices = font_notices::FontNotices::default();
    fs::create_dir_all(stage.root.join(ASSETS)).context("stage assets directory")?;
    while let Some((id, expected)) = pending.pop() {
        stage.poll()?;
        if let Some(&actual) = exported.get(&id) {
            check_hash(&id, expected, actual)?;
            continue;
        }

        let relative = Path::new(ASSETS).join(id.relative_path());
        let data = read_file(&directory.require(&id)?)?;
        let asset = Asset::decode(&data).with_context(|| format!("decode asset {id}"))?;
        ensure!(
            asset.id == id,
            "asset {id} declares a different ID {}",
            asset.id
        );
        check_hash(&id, expected, asset.hash)?;
        match asset.kind {
            AssetKind::Mesh => {
                let mesh = Mesh::decode(&asset).with_context(|| format!("validate mesh {id}"))?;
                check_embedded_textures(stage, &id, mesh.imported_materials())?;
            }
            AssetKind::Texture => {
                Texture::decode(&asset)?
                    .transcode(false)
                    .with_context(|| format!("validate texture {id}"))?;
            }
            AssetKind::Animation => {
                let skin = SkinAsset::decode(&asset)
                    .with_context(|| format!("validate animation {id}"))?;
                check_embedded_textures(
                    stage,
                    &id,
                    skin.surfaces()
                        .and_then(|surfaces| surfaces.materials.as_ref()),
                )?;
            }
            AssetKind::Environment => {
                EnvironmentMap::decode(&asset)
                    .with_context(|| format!("validate environment {id}"))?;
            }
            AssetKind::Font => {
                let font = FontAsset::decode(&asset)?;
                font.atlas
                    .transcode(false)
                    .with_context(|| format!("validate font atlas {id}"))?;
                font_notices.record(&id, &font.source);
            }
        }

        stage
            .add(&relative, data.as_slice())
            .with_context(|| format!("stage asset {id}"))?;
        exported.insert(id, asset.hash);
        pending.extend(
            asset
                .dependencies
                .into_iter()
                .filter(|dependency| dependency.kind == DependencyKind::Asset)
                .map(|dependency| (dependency.id, Some(dependency.hash))),
        );
    }
    Ok(font_notices)
}

fn check_embedded_textures(
    stage: &mut Stage<'_>,
    asset: &AssetId,
    materials: Option<&MeshMaterials>,
) -> Result<()> {
    if let Some(materials) = materials {
        for (id, texture) in &materials.textures {
            stage.poll()?;
            texture
                .transcode(false)
                .with_context(|| format!("validate embedded texture {id} in asset {asset}"))?;
        }
    }
    Ok(())
}

fn check_hash(id: &AssetId, expected: Option<ContentHash>, actual: ContentHash) -> Result<()> {
    ensure!(
        expected.is_none_or(|expected| actual == expected),
        "asset {id} has a stale dependency hash"
    );
    Ok(())
}

fn export_audio<'a>(
    assets: &RuntimeAssetDir,
    stage: &mut Stage<'_>,
    ids: impl Iterator<Item = &'a AssetId>,
    cue: bool,
) -> Result<()> {
    for id in ids {
        stage.poll()?;
        let relative = Path::new(ASSETS).join(runtime_relative_path(id)?);
        let source = assets.require(id).map_err(|error| {
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == ErrorKind::NotFound)
            {
                error.context(format!("find project file {}", relative.display()))
            } else {
                error
            }
        })?;
        let (wave, size) = if cue {
            open_cue_wave(&source)
        } else {
            open_wave(&source)
        }
        .with_context(|| format!("validate audio asset {id}"))?;
        let copied = stage
            .add(&relative, wave.take(size))
            .with_context(|| format!("stage audio asset {id}"))?;
        ensure!(
            copied == size,
            "audio asset {id} was truncated during export"
        );
    }
    Ok(())
}

fn export_scripts<'a>(
    assets: &RuntimeAssetDir,
    stage: &mut Stage<'_>,
    ids: impl Iterator<Item = &'a AssetId>,
) -> Result<()> {
    for id in ids {
        stage.poll()?;
        let relative = Path::new(ASSETS).join(runtime_relative_path(id)?);
        let source = assets.load_script(id)?;
        stage
            .add(&relative, source.as_bytes())
            .with_context(|| format!("stage script asset {id}"))?;
    }
    Ok(())
}

fn export_plugins<'a>(
    assets: &RuntimeAssetDir,
    stage: &mut Stage<'_>,
    ids: impl Iterator<Item = &'a AssetId>,
) -> Result<()> {
    for id in ids {
        stage.poll()?;
        let relative = Path::new(ASSETS).join(runtime_relative_path(id)?);
        let source = assets.load_wasm_plugin(id)?;
        stage
            .add(&relative, source.as_slice())
            .with_context(|| format!("stage Wasm plugin asset {id}"))?;
    }
    Ok(())
}

fn open_player(source: &Path) -> Result<(File, Metadata)> {
    let metadata =
        fs::metadata(source).with_context(|| format!("inspect player {}", source.display()))?;
    ensure!(
        metadata.is_file(),
        "player {} must be a regular file",
        source.display()
    );
    let player = File::open(source).with_context(|| format!("open player {}", source.display()))?;
    let metadata = player.metadata().context("inspect player executable")?;
    ensure!(
        metadata.is_file(),
        "player {} must be a regular file",
        source.display()
    );
    Ok((player, metadata))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn destination_check_matches_export_for_unusable_paths() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("source");
    fs::create_dir(&project)?;
    let file = root.path().join("file");
    fs::write(&file, b"keep")?;
    for (output, replace, expected) in [
        (file.join("package"), false, "must be a directory"),
        (file, false, "already exists"),
        (project.clone(), true, "cannot contain the source project"),
        (root.path().join("absent"), true, "no existing package"),
    ] {
        let readiness = check_destination(&project, &output, replace).unwrap_err();
        let mode = if replace {
            Mode::Replace {
                output: &output,
                verify: false,
            }
        } else {
            Mode::Export {
                output: &output,
                verify: false,
            }
        };
        let worker = execute(
            Request {
                project_root: &project,
                manifest: &[],
                player: Path::new("unused"),
                mode,
            },
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(readiness.to_string().contains(expected), "{readiness:#}");
        assert_eq!(readiness.to_string(), worker.to_string());
    }
    let new_output = root.path().join("new package");
    check_destination(&project, &new_output, false)?;
    assert!(!new_output.exists());
    Ok(())
}
