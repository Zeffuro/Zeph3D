use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use zeph_asset::{
    Asset, AssetId, AssetKind, ContentHash, DependencyKind, Mesh, SkinAsset, Texture, load_script,
    load_wasm_plugin, open_wave, read_file,
};
use zeph_fs::install_directory as install;
use zeph_render::Project;

const MANIFEST: &str = "project.json";
const ASSETS: &str = "assets";

pub fn pack(player: &Path, project: &Path, output: &Path) -> Result<()> {
    let output_name = output.file_name().context("output must name a directory")?;
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = parent
        .canonicalize()
        .with_context(|| format!("find output parent {}", parent.display()))?;
    let output = parent.join(output_name);
    match fs::symlink_metadata(&output) {
        Ok(_) => bail!("output {} already exists", output.display()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("inspect {}", output.display())),
    }

    let project = project
        .canonicalize()
        .with_context(|| format!("find project directory {}", project.display()))?;
    let manifest = read_file(&project_file(&project, Path::new(MANIFEST))?)?;
    let plan = Project::read_manifest(manifest.as_slice()).context("validate project manifest")?;
    let stage = tempfile::Builder::new()
        .prefix(".zeph-pack-")
        .tempdir_in(parent)
        .context("create package staging directory")?;
    fs::write(stage.path().join(MANIFEST), manifest).context("stage project manifest")?;
    export_assets(&project, stage.path(), plan.cooked_asset_ids())?;
    export_audio(&project, stage.path(), plan.audio_asset_ids())?;
    export_scripts(&project, stage.path(), plan.script_asset_ids())?;
    export_plugins(&project, stage.path(), plan.plugin_asset_ids())?;
    Project::load(stage.path()).context("validate standalone project")?;
    copy_player(player, stage.path())?;

    install(stage.path(), &output)
        .with_context(|| format!("install package at {}", output.display()))?;
    let _ = stage.keep();
    Ok(())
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
    project: &Path,
    stage: &Path,
    ids: impl Iterator<Item = &'a AssetId>,
) -> Result<()> {
    let mut pending: Vec<_> = ids.cloned().map(|id| (id, None)).collect();
    let mut exported = HashMap::new();
    fs::create_dir(stage.join(ASSETS)).context("stage assets directory")?;
    while let Some((id, expected)) = pending.pop() {
        if let Some(&actual) = exported.get(&id) {
            check_hash(&id, expected, actual)?;
            continue;
        }

        let relative = Path::new(ASSETS).join(id.relative_path());
        let data = read_file(&project_file(project, &relative)?)?;
        let asset = Asset::decode(&data).with_context(|| format!("decode asset {id}"))?;
        ensure!(
            asset.id == id,
            "asset {id} declares a different ID {}",
            asset.id
        );
        check_hash(&id, expected, asset.hash)?;
        match asset.kind {
            AssetKind::Mesh => {
                Mesh::decode(&asset).with_context(|| format!("validate mesh {id}"))?;
            }
            AssetKind::Texture => {
                Texture::decode(&asset)?
                    .transcode(false)
                    .with_context(|| format!("validate texture {id}"))?;
            }
            AssetKind::Animation => {
                SkinAsset::decode(&asset).with_context(|| format!("validate animation {id}"))?;
            }
        }

        let destination = stage.join(relative);
        fs::create_dir_all(destination.parent().expect("asset path has a parent"))?;
        fs::write(&destination, &data).with_context(|| format!("stage asset {id}"))?;
        exported.insert(id, asset.hash);
        pending.extend(
            asset
                .dependencies
                .into_iter()
                .filter(|dependency| dependency.kind == DependencyKind::Asset)
                .map(|dependency| (dependency.id, Some(dependency.hash))),
        );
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
    project: &Path,
    stage: &Path,
    ids: impl Iterator<Item = &'a AssetId>,
) -> Result<()> {
    for id in ids {
        let relative = Path::new(ASSETS).join(id.audio_relative_path()?);
        let source = project_file(project, &relative)?;
        let (wave, size) =
            open_wave(&source).with_context(|| format!("validate audio asset {id}"))?;
        let destination = stage.join(relative);
        fs::create_dir_all(destination.parent().expect("asset path has a parent"))?;
        let mut output = File::create_new(&destination)?;
        let copied = io::copy(&mut wave.take(size), &mut output)
            .with_context(|| format!("stage audio asset {id}"))?;
        ensure!(
            copied == size,
            "audio asset {id} was truncated during export"
        );
    }
    Ok(())
}

fn export_scripts<'a>(
    project: &Path,
    stage: &Path,
    ids: impl Iterator<Item = &'a AssetId>,
) -> Result<()> {
    for id in ids {
        let destination = stage.join(ASSETS).join(id.script_relative_path()?);
        let source = load_script(project, id)?;
        fs::create_dir_all(destination.parent().expect("asset path has a parent"))?;
        File::create_new(&destination)?
            .write_all(source.as_bytes())
            .with_context(|| format!("stage script asset {id}"))?;
    }
    Ok(())
}

fn export_plugins<'a>(
    project: &Path,
    stage: &Path,
    ids: impl Iterator<Item = &'a AssetId>,
) -> Result<()> {
    for id in ids {
        let destination = stage.join(ASSETS).join(id.plugin_relative_path()?);
        let source = load_wasm_plugin(project, id)?;
        fs::create_dir_all(destination.parent().expect("asset path has a parent"))?;
        File::create_new(&destination)?
            .write_all(&source)
            .with_context(|| format!("stage Wasm plugin asset {id}"))?;
    }
    Ok(())
}

fn copy_player(source: &Path, stage: &Path) -> Result<()> {
    let mut player =
        File::open(source).with_context(|| format!("open player {}", source.display()))?;
    let metadata = player.metadata().context("inspect player executable")?;
    ensure!(
        metadata.is_file(),
        "player {} must be a regular file",
        source.display()
    );
    let destination = stage.join(format!("zeph-player{}", std::env::consts::EXE_SUFFIX));
    let mut output = File::create_new(&destination).context("stage player executable")?;
    io::copy(&mut player, &mut output).context("copy player executable")?;
    output
        .set_permissions(metadata.permissions())
        .context("preserve player permissions")?;
    Ok(())
}

#[cfg(test)]
mod tests;
