mod legacy;

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use tempfile::NamedTempFile;
use zeph_asset::{Asset, AssetId, AssetKind, CookedAssetDir, SkinAsset, encode, read_file};
use zeph_render::{
    EntityVisual,
    editing::{EditCommand, EntityPropertyEdit},
};

use super::{
    Job, JobKind, JobResult, Outcome, import,
    jobs::{self, JobProgress},
};
use crate::editor::{Editor, scene_entities};

struct ClipTarget {
    document: PathBuf,
    scene: String,
    revision: u64,
    entity: String,
    asset: AssetId,
    skin: Arc<SkinAsset>,
    managed_source: Option<PathBuf>,
}

pub(super) struct BoundClips {
    target: ClipTarget,
    id: AssetId,
    file: NamedTempFile,
    added: usize,
}

impl Editor {
    pub(in crate::editor) fn start_clip_binding(&mut self, source: &str) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.assets.is_busy(),
            "Wait for the current asset job to finish"
        );
        ensure!(
            !self.session.has_active_transaction() && self.entities.selection_count() == 1,
            "Select one skinned visual and finish the active edit"
        );
        let entity = self
            .entities
            .selected()
            .context("Select a skinned visual")?;
        let visual = scene_entities(&self.session, &self.selected)
            .and_then(|scene| scene.entities.iter().find(|row| row.id == entity))
            .and_then(|entity| entity.visual.as_ref());
        let Some(EntityVisual::Skinned { asset, .. }) = visual else {
            anyhow::bail!("Select the character's skinned visual in the Hierarchy");
        };
        let document = self
            .document
            .as_ref()
            .context("Open a saved project first")?;
        let target = ClipTarget {
            document: document.path().to_owned(),
            scene: self.selected.clone(),
            revision: self.session.revision(),
            entity: entity.to_owned(),
            managed_source: self
                .assets
                .index
                .cooked_row(asset)
                .and_then(|row| self.assets.index.primary_source(row))
                .map(Path::to_owned),
            asset: asset.clone(),
            skin: Arc::clone(
                self.session
                    .project()
                    .shared_animation_asset(asset)
                    .context("Load the character's skin first")?,
            ),
        };
        let root = document.root().to_owned();
        let source = source.to_owned();
        let cooker = self.assets.form.cooker_path();
        self.assets.job = Some(Job::start(JobKind::BindClips, move |progress| {
            Ok(JobResult::BoundClips(stage(
                &root,
                &source,
                target,
                cooker.as_deref(),
                progress,
            )?))
        })?);
        self.assets.outcome = Outcome::Ready;
        self.error = None;
        Ok(())
    }

    pub(in crate::editor) fn finish_clip_binding(&mut self) {
        let Some(result) = self.assets.clip_binding.take() else {
            return;
        };
        if let Err(error) = result
            .map_err(anyhow::Error::msg)
            .and_then(|binding| self.apply_clip_binding(binding))
        {
            self.error = Some(format!("Add clips: {error:#}"));
        }
    }

    fn apply_clip_binding(&mut self, binding: BoundClips) -> Result<()> {
        self.ensure_editing()?;
        let BoundClips {
            target,
            id,
            file,
            added,
        } = binding;
        let document = self
            .document
            .as_ref()
            .context("Reopen the character project")?;
        ensure!(
            document.path() == target.document
                && self.selected == target.scene
                && self.session.revision() == target.revision
                && !self.session.has_active_transaction()
                && self.entities.selection_count() == 1
                && self.entities.selected() == Some(target.entity.as_str())
                && self
                    .session
                    .project()
                    .shared_animation_asset(&target.asset)
                    .is_some_and(|skin| Arc::ptr_eq(skin, &target.skin)),
            "The character or scene changed during import. Select the visual and add the clips again."
        );
        let mut visual = scene_entities(&self.session, &target.scene)
            .and_then(|scene| scene.entities.iter().find(|row| row.id == target.entity))
            .and_then(|entity| entity.visual.clone())
            .context("The skinned visual was removed")?;
        let EntityVisual::Skinned { asset, .. } = &mut visual else {
            anyhow::bail!("The selected visual changed during import");
        };
        ensure!(
            *asset == target.asset,
            "The selected animation asset changed during import"
        );
        *asset = id.clone();
        let root = jobs::project_root(document.root())?;
        let relative = install(&root, &id, file)?;
        self.assets.select_after_scan = Some(relative);
        self.assets.reveal_after_scan = true;
        if let Err(error) = self.assets.refresh() {
            self.assets.watch_warning = Some(format!("Refresh Assets: {error:#}"));
        }
        self.apply_edit(EditCommand::SetEntityProperty {
            scene: target.scene.clone(),
            entities: vec![target.entity.clone()],
            property: EntityPropertyEdit::Visual {
                value: Some(visual),
            },
        })
        .with_context(|| format!("{id} is in Assets, but could not be assigned"))?;
        self.status = format!(
            "Added {added} {} to {}. Choose a clip in the Inspector.",
            if added == 1 { "clip" } else { "clips" },
            target.entity
        );
        Ok(())
    }
}

fn stage(
    root: &Path,
    source: &str,
    target: ClipTarget,
    cooker: Option<&Path>,
    progress: &JobProgress,
) -> Result<BoundClips> {
    let root = jobs::project_root(root)?;
    let directory = CookedAssetDir::open(&root.join("assets"))?;
    let donor = if let Ok(id) = AssetId::parse(source) {
        ensure!(
            directory.kind(&id)? == AssetKind::Animation,
            "Choose an animation asset"
        );
        directory.require(&id)?
    } else {
        root.join(source)
            .canonicalize()
            .with_context(|| format!("Find the animation file {source}"))?
    };
    ensure!(
        donor.is_file(),
        "Choose a glTF, GLB or cooked animation file"
    );
    let scratch = tempfile::Builder::new()
        .prefix(".zeph-clips-")
        .tempdir_in(&root)?;
    let cooker = import::resolve_cooker(cooker)?;
    let base = scratch.path().join("target.zasset");
    {
        let bytes = read_file(&directory.require(&target.asset)?)?;
        let asset = Asset::decode(&bytes)?;
        let skin = SkinAsset::decode(&asset)?;
        ensure!(
            asset.id == target.asset && skin == *target.skin,
            "The character asset changed on disk. Refresh or reopen the project and try again."
        );
        if matches!(
            asset.schema_version,
            SkinAsset::IMPORTED_SCHEMA_VERSION | SkinAsset::SURFACES_SCHEMA_VERSION
        ) {
            let managed_source = target.managed_source.as_ref().map(|path| root.join(path));
            legacy::write_target(
                scratch.path(),
                &base,
                &asset,
                skin,
                managed_source.as_deref(),
                &cooker,
                progress,
            )?;
        } else {
            std::fs::write(&base, bytes)?;
        }
    }
    let stem = target.asset.as_str().rsplit('/').next().unwrap();
    let stem = &stem[..stem.len().min(48)];
    let donor_id = if super::source::extension(&donor) == "zasset" {
        Some(Asset::decode(&read_file(&donor)?)?.id)
    } else {
        None
    };
    let mut provisional = AssetId::parse(format!("anim/{stem}-binding"))?;
    while provisional == target.asset || donor_id.as_ref() == Some(&provisional) {
        provisional = AssetId::parse(format!("{provisional}-2"))?;
    }
    let output = scratch.path().join("bound.zasset");
    let mut command = Command::new(cooker);
    command
        .arg("bind-clips")
        .arg(&donor)
        .arg(provisional.as_str())
        .arg(&output)
        .arg("--target")
        .arg(base);
    import::run_cooker(&mut command, scratch.path(), progress)?;

    let bytes = read_file(&output)?;
    let asset = Asset::decode(&bytes)?;
    ensure!(
        asset.id == provisional && asset.kind == AssetKind::Animation,
        "Cooker returned a different asset"
    );
    let count = SkinAsset::decode(&asset)?.clips().len();
    ensure!(
        count > target.skin.clips().len(),
        "The source adds no new clips"
    );
    let added = count - target.skin.clips().len();
    let digest = blake3::Hash::from_bytes(asset.hash).to_hex();
    let id = AssetId::parse(format!("anim/{stem}-clips-{}", &digest[..16]))?;
    let encoded = encode(
        &id,
        asset.kind,
        asset.schema_version,
        &asset.dependencies,
        asset.payload,
    )?;
    let mut file = NamedTempFile::new_in(root)?;
    file.write_all(&encoded)?;
    file.as_file().sync_all()?;
    Ok(BoundClips {
        target,
        id,
        file,
        added,
    })
}

fn install(root: &Path, id: &AssetId, file: NamedTempFile) -> Result<PathBuf> {
    let relative = Path::new("assets").join(id.relative_path());
    let directory = CookedAssetDir::open(&root.join("assets"))?;
    if let Some(existing) = directory.find(id)? {
        ensure!(
            read_file(&existing)? == read_file(file.path())?,
            "An asset with the same ID already exists. Refresh and retry."
        );
        return Ok(existing.strip_prefix(root)?.to_owned());
    }
    import::prepare_parent(root, &relative, true)?;
    file.persist_noclobber(root.join(&relative))
        .with_context(|| format!("Install {id} in Assets"))?;
    Ok(relative)
}
