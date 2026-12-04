use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use url::Url;
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

use super::{
    AssetBrowser, Kind, ScriptEditor,
    preview::{self, Preview},
};
use crate::editor::script_editor::{ScriptDocument, ScriptFile, language::RenameFileEdits};

#[cfg(test)]
mod tests;

const MAX_SNAPSHOT_FILES: usize = 512;
const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

pub(super) struct Inputs {
    pub(super) snapshot: Snapshot,
    pub(super) peers: Vec<(PathBuf, String)>,
}

pub(super) struct Snapshot {
    origin: ScriptFile,
    root: PathBuf,
    files: BTreeMap<PathBuf, Source>,
}

struct Source {
    file: ScriptFile,
    disk: blake3::Hash,
    buffer: blake3::Hash,
}

pub(super) struct Batch {
    root: PathBuf,
    pub(super) changes: Vec<Change>,
}

pub(super) struct Change {
    pub(super) path: PathBuf,
    file: ScriptFile,
    before: String,
    pub(super) preview: Preview,
    before_revision: Option<u64>,
    after_revision: Option<u64>,
}

impl Snapshot {
    pub(super) fn capture(
        dock: &ScriptEditor,
        assets: &AssetBrowser,
        root: &Path,
        origin: ScriptFile,
    ) -> Result<Inputs> {
        let root = root.canonicalize()?;
        let files = scoped_files(dock, assets, &root, &origin)?;
        ensure!(
            files.len() <= MAX_SNAPSHOT_FILES,
            "Too many source files for a rename preview"
        );
        let mut sources = BTreeMap::new();
        let mut peers = Vec::new();
        let mut bytes = 0;
        for file in files {
            let (path, text) = ScriptDocument::read(assets, &file.id, file.module.as_deref())
                .with_context(|| format!("Read source {}", file.id))?;
            let effective = if let Some(open) = find(dock, &file) {
                ensure!(
                    open.path == path
                        && open.saved == text
                        && open.text.len() <= MAX_SCRIPT_SOURCE_BYTES,
                    "Reload {} before renaming. Its open buffer differs from the saved source.",
                    path.display()
                );
                open.text.as_str()
            } else {
                text.as_str()
            };
            bytes += effective.len();
            ensure!(
                bytes <= MAX_SNAPSHOT_BYTES,
                "Source snapshot exceeds the 16 MiB rename limit"
            );
            let buffer = digest(effective);
            if file != origin {
                peers.push((path.clone(), effective.to_owned()));
            }
            let key = path_key(&path).context("Cannot address a project source file")?;
            let disk = digest(&text);
            ensure!(
                sources.insert(key, Source { file, disk, buffer }).is_none(),
                "Multiple project files point to {}",
                path.display()
            );
        }
        Ok(Inputs {
            snapshot: Self {
                origin,
                root,
                files: sources,
            },
            peers,
        })
    }

    pub(super) fn validate(&self, dock: &ScriptEditor, assets: &AssetBrowser) -> Result<()> {
        ensure!(
            dock.active
                .map(|index| document_file(&dock.documents[index]))
                .as_ref()
                == Some(&self.origin),
            "The source tab changed. Start the rename again."
        );
        let files = scoped_files(dock, assets, &self.root, &self.origin)?;
        ensure!(
            files.len() == self.files.len()
                && self
                    .files
                    .values()
                    .all(|source| files.contains(&source.file)),
            "The set of source files changed. Review a new preview."
        );
        for (key, source) in &self.files {
            let (path, disk) =
                ScriptDocument::read(assets, &source.file.id, source.file.module.as_deref())?;
            let effective =
                find(dock, &source.file).map_or(disk.as_str(), |open| open.text.as_str());
            ensure!(
                path_key(&path).as_ref() == Some(key)
                    && digest(&disk) == source.disk
                    && digest(effective) == source.buffer,
                "{} changed since the rename began. Review a new preview.",
                path.display()
            );
        }
        Ok(())
    }

    pub(super) fn preview(
        &self,
        dock: &ScriptEditor,
        assets: &AssetBrowser,
        edits: Vec<RenameFileEdits>,
    ) -> Result<Batch> {
        self.validate(dock, assets)?;
        let mut changes = Vec::new();
        let mut seen = HashSet::new();
        for edit in edits {
            let key = edit
                .uri
                .to_file_path()
                .ok()
                .context("Cannot address a rename result")?;
            ensure!(
                seen.insert(key.clone()),
                "Multiple edit sets target {}",
                key.display()
            );
            let source = self.files.get(&key).with_context(|| {
                format!(
                    "Rename includes a file outside the editable sources: {}",
                    key.display()
                )
            })?;
            let file = &source.file;
            let (path, disk) = ScriptDocument::read(assets, &file.id, file.module.as_deref())?;
            let before = find(dock, file).map_or(disk.as_str(), |open| open.text.as_str());
            ensure!(
                path_key(&path).as_ref() == Some(&key)
                    && digest(&disk) == source.disk
                    && digest(before) == source.buffer,
                "{} changed since the rename began",
                path.display()
            );
            ensure!(
                !std::fs::metadata(&path)?.permissions().readonly(),
                "{} is read-only",
                path.display()
            );
            if let Some(preview) =
                preview::build(before, &edit.edits).map_err(anyhow::Error::msg)?
            {
                changes.push(Change {
                    path,
                    file: file.clone(),
                    before: before.into(),
                    preview,
                    before_revision: None,
                    after_revision: None,
                });
            }
        }
        ensure!(!changes.is_empty(), "No symbol edits were returned");
        changes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Ok(Batch {
            root: self.root.clone(),
            changes,
        })
    }
}

impl Batch {
    pub(super) fn contains(&self, document: &ScriptDocument) -> bool {
        self.changes
            .iter()
            .any(|change| change.path == document.path)
    }

    pub(super) fn buffers_match(&self, dock: &ScriptEditor, forward: bool) -> bool {
        self.changes.iter().all(|change| {
            find(dock, &change.file).is_none_or(|open| open.text == change.expected(forward))
        })
    }

    pub(super) fn apply(
        &mut self,
        dock: &mut ScriptEditor,
        assets: &AssetBrowser,
        forward: bool,
    ) -> Result<()> {
        ensure!(
            assets.source_project_root().canonicalize()? == self.root,
            "The project changed. Start the rename again."
        );
        let mut replacements = Vec::with_capacity(self.changes.len());
        for change in &self.changes {
            let file = &change.file;
            let disk = ScriptDocument::load(assets, file.id.clone(), file.module.clone())?;
            ensure!(
                disk.path == change.path,
                "{} moved on disk",
                change.path.display()
            );
            ensure!(
                !std::fs::metadata(&disk.path)?.permissions().readonly(),
                "{} is read-only",
                disk.path.display()
            );
            let index = dock
                .documents
                .iter()
                .position(|doc| doc.id == file.id && doc.module == file.module);
            match index.map(|i| &dock.documents[i]) {
                Some(open)
                    if open.path == disk.path
                        && open.text == change.expected(forward)
                        && open.saved == disk.text => {}
                None if disk.text == change.expected(forward) => {}
                _ => bail!(
                    "{} has changed. Reopen or undo those edits first.",
                    change.path.display()
                ),
            }
            replacements.push((index, disk, change.expected(!forward).to_owned()));
        }
        for (change, (index, disk, text)) in self.changes.iter_mut().zip(replacements) {
            let index = index.unwrap_or_else(|| {
                dock.documents.push(disk);
                dock.documents.len() - 1
            });
            let document = &mut dock.documents[index];
            let (previous, next) = if forward {
                (&mut change.before_revision, change.after_revision)
            } else {
                (&mut change.after_revision, change.before_revision)
            };
            *previous = Some(document.revision);
            document.replace_text(text, next);
        }
        dock.language.invalidate(false);
        dock.rust_language.invalidate(false);
        dock.invalidate_source_overlays();
        dock.focus_source = true;
        Ok(())
    }
}

impl Change {
    fn expected(&self, forward: bool) -> &str {
        if forward {
            &self.before
        } else {
            &self.preview.text
        }
    }
}

fn find<'a>(dock: &'a ScriptEditor, file: &ScriptFile) -> Option<&'a ScriptDocument> {
    dock.documents
        .iter()
        .find(|doc| doc.id == file.id && doc.module == file.module)
}

pub(super) fn document_file(document: &ScriptDocument) -> ScriptFile {
    ScriptFile {
        id: document.id.clone(),
        module: document.module.clone(),
    }
}

fn path_key(path: &Path) -> Option<PathBuf> {
    Url::from_file_path(path).ok()?.to_file_path().ok()
}

fn digest(text: &str) -> blake3::Hash {
    blake3::hash(text.as_bytes())
}

fn scoped_files(
    dock: &ScriptEditor,
    assets: &AssetBrowser,
    _root: &Path,
    origin: &ScriptFile,
) -> Result<HashSet<ScriptFile>> {
    let luau = Kind::of(&origin.id) == Kind::Luau;
    let mut files: HashSet<_> = dock
        .documents
        .iter()
        .filter(|doc| {
            if luau {
                doc.is_luau()
            } else {
                doc.id == origin.id
            }
        })
        .map(document_file)
        .collect();
    files.insert(origin.clone());
    if luau {
        files.extend(assets.scripts().iter().cloned().map(ScriptFile::from));
    } else {
        #[cfg(feature = "wasm")]
        {
            files.insert(origin.id.clone().into());
            files.extend(
                crate::editor::project_rust::sources::list_for_build(_root, &origin.id)?
                    .into_iter()
                    .map(|module| ScriptFile {
                        id: origin.id.clone(),
                        module: Some(module),
                    }),
            );
        }
    }
    Ok(files)
}
