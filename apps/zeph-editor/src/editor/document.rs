use std::{
    fs,
    io::{Read, Write},
    path::{self, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_render::{
    SceneDocuments, editing::EditSession, is_project_descriptor, project_manifest_path,
};

const MAX_DRAFT_BYTES: u64 = 4 * 1024 * 1024;
const DRAFT_VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    version: u32,
    source: String,
    manifest: serde_json::Value,
}

pub(crate) struct Document {
    manifest: PathBuf,
    target: PathBuf,
    root_identity: PathBuf,
    saved_bytes: Vec<u8>,
    scenes: SceneDocuments,
}

impl Document {
    pub(crate) fn load(path: &Path) -> Result<(Self, EditSession)> {
        Self::load_with_progress(path, |_| {})
    }

    pub(super) fn load_with_progress(
        path: &Path,
        mut progress: impl FnMut(&'static str),
    ) -> Result<(Self, EditSession)> {
        progress("Reading project manifest");
        let manifest = project_manifest_path(&path::absolute(path)?);
        let (target, saved_bytes) = read_manifest(&manifest)?;
        progress("Loading project data");
        let session = EditSession::load_manifest(&manifest)?;
        progress("Checking project files");
        let scenes = session.project().scene_documents().clone();
        let root_identity =
            fs::canonicalize(manifest.parent().context("manifest has no directory")?)
                .context("resolve project directory")?;
        let document = Self {
            manifest,
            target,
            root_identity,
            saved_bytes,
            scenes,
        };
        document
            .check_source()
            .context("project manifest changed while opening, reopen the project")?;
        Ok((document, session))
    }

    pub(crate) fn root(&self) -> &Path {
        self.manifest
            .parent()
            .expect("loaded manifest has a parent")
    }

    pub(super) fn path(&self) -> &Path {
        &self.manifest
    }

    pub(super) fn same_source(&self, other: &Self) -> bool {
        self.target == other.target
    }

    pub(super) fn source_path(&self) -> &Path {
        &self.target
    }

    pub(super) fn project_root_identity(&self) -> &Path {
        &self.root_identity
    }

    pub(super) fn draft_exists(&self) -> bool {
        self.draft_path().is_file()
    }

    fn draft_path(&self) -> PathBuf {
        let mut name = self.manifest.as_os_str().to_os_string();
        name.push(".zeph-editor-draft");
        PathBuf::from(name)
    }

    fn source_fingerprint(&self) -> String {
        self.scenes
            .fingerprint(&self.saved_bytes)
            .to_hex()
            .to_string()
    }

    pub(super) fn write_draft(&self, session: &EditSession) -> Result<()> {
        ensure!(
            !session.has_active_transaction() && session.is_dirty(),
            "a recovery draft requires committed unsaved edits"
        );
        self.check_source()
            .context("project manifest changed on disk; use Save As to keep the current edits")?;
        let manifest = serde_json::from_slice(&session.manifest_json()?)?;
        let bytes = serde_json::to_vec(&Draft {
            version: DRAFT_VERSION,
            source: self.source_fingerprint(),
            manifest,
        })?;
        ensure!(
            bytes.len() as u64 <= MAX_DRAFT_BYTES,
            "recovery draft exceeds 4 MiB"
        );
        let mut file = tempfile::NamedTempFile::new_in(self.root())?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        let path = self.draft_path();
        file.persist(&path)
            .map_err(|error| error.error)
            .with_context(|| format!("write recovery draft {}", path.display()))?;
        Ok(())
    }

    pub(super) fn restore_draft(&self, session: &mut EditSession) -> Result<()> {
        self.check_source()
            .context("project manifest changed on disk; reopen it before restoring a draft")?;
        let path = self.draft_path();
        let file =
            fs::File::open(&path).with_context(|| format!("open draft {}", path.display()))?;
        let mut bytes = Vec::new();
        file.take(MAX_DRAFT_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_DRAFT_BYTES,
            "recovery draft exceeds 4 MiB"
        );
        let draft: Draft = serde_json::from_slice(&bytes)?;
        ensure!(
            draft.version == DRAFT_VERSION,
            "unsupported recovery draft version"
        );
        ensure!(
            draft.source == self.source_fingerprint(),
            "draft belongs to an older version of this manifest"
        );
        let bytes = serde_json::to_vec(&draft.manifest)?;
        session.restore_manifest(self.root(), bytes.as_slice())
    }

    pub(super) fn save_as(&mut self, session: &mut EditSession, path: &Path) -> Result<()> {
        ensure!(
            !session.has_active_transaction(),
            "finish or cancel the active edit before saving"
        );
        let manifest = path::absolute(path)?;
        if manifest == self.manifest {
            return self.save(session);
        }
        let directory = manifest.parent().context("manifest has no directory")?;
        let root = fs::canonicalize(self.root()).context("resolve project directory")?;
        ensure!(
            fs::canonicalize(directory).context("resolve destination directory")? == root,
            "Save As requires a manifest in the current project directory"
        );
        ensure!(
            is_project_manifest_name(&manifest),
            "Save As requires a .zephproject or .json filename"
        );
        let filename = manifest.file_name().context("manifest has no filename")?;
        let target = root.join(filename);
        session.validate_runtime_ui_sources(&root)?;
        let independent = SceneDocuments::default();
        let split = self.scenes.is_split() || is_project_descriptor(&manifest);
        let prepared = session.prepare_manifest(&root, split.then_some(&independent))?;
        install_copy(&target, prepared.bytes())?;
        self.manifest = manifest;
        self.target = target;
        self.root_identity = root;
        (self.saved_bytes, self.scenes) = prepared.commit();
        session.mark_saved()
    }

    pub(crate) fn save(&mut self, session: &mut EditSession) -> Result<()> {
        ensure!(
            !session.has_active_transaction(),
            "finish or cancel the active edit before saving"
        );
        session.validate_runtime_ui_sources(self.root())?;
        if self.scenes.is_split() {
            self.check_source()
                .context("project changed on disk, reopen the project or use Save Copy")?;
        }
        let prepared = session
            .prepare_manifest(self.root(), self.scenes.is_split().then_some(&self.scenes))?;
        let directory = self.target.parent().context("manifest has no directory")?;
        let mut file = tempfile::NamedTempFile::new_in(directory)
            .with_context(|| format!("create temporary manifest in {}", directory.display()))?;
        file.write_all(prepared.bytes())
            .context("write temporary manifest")?;
        #[cfg(unix)]
        {
            let permissions = fs::metadata(&self.target)
                .context("project manifest changed on disk, reopen the project or use Save Copy")?
                .permissions();
            file.as_file()
                .set_permissions(permissions)
                .context("preserve manifest permissions")?;
        }
        file.as_file()
            .sync_all()
            .context("sync temporary manifest")?;

        self.check_source()
            .context("project manifest changed on disk, reopen the project or use Save Copy")?;
        file.persist(&self.target)
            .map_err(|error| error.error)
            .with_context(|| format!("replace {}", self.manifest.display()))?;
        (self.saved_bytes, self.scenes) = prepared.commit();
        session.mark_saved()
    }

    pub(super) fn check_source(&self) -> Result<()> {
        let (target, bytes) = read_manifest(&self.manifest)?;
        ensure!(
            target == self.target && bytes == self.saved_bytes,
            "{} differs from the loaded manifest",
            self.manifest.display()
        );
        self.scenes.check(self.root())
    }
}

fn is_project_manifest_name(path: &Path) -> bool {
    is_project_descriptor(path)
        || path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

pub(super) fn install_copy(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)
        .map_err(|error| error.error)
        .with_context(|| format!("install manifest {}", path.display()))?;
    Ok(())
}

fn read_manifest(manifest: &Path) -> Result<(PathBuf, Vec<u8>)> {
    let target =
        fs::canonicalize(manifest).with_context(|| format!("resolve {}", manifest.display()))?;
    let metadata =
        fs::metadata(&target).with_context(|| format!("inspect {}", manifest.display()))?;
    ensure!(metadata.is_file(), "{} is not a file", manifest.display());
    let bytes = fs::read(&target).with_context(|| format!("read {}", manifest.display()))?;
    Ok((target, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_render::{EntityTransform, editing::EditCommand};

    #[test]
    fn save_as_native_descriptor_keeps_inline_source_and_becomes_folder_default() -> Result<()> {
        let root = tempfile::tempdir()?;
        let inline = root.path().join("project.json");
        let native = root.path().join(zeph_render::PROJECT_MANIFEST);
        fs::write(&inline, MANIFEST)?;
        let (mut document, mut session) = Document::load(root.path())?;
        assert_eq!(document.path(), inline);
        session.execute(EditCommand::SetProjectTitle {
            title: "Split copy".into(),
        })?;
        document.save_as(&mut session, &native)?;
        assert_eq!(document.path(), native);
        assert!(document.scenes.is_split());
        assert_eq!(fs::read(&inline)?, MANIFEST);
        assert_eq!(Document::load(root.path())?.1.project().title, "Split copy");
        assert_eq!(Document::load(&inline)?.1.project().title, "Project");
        Ok(())
    }

    const MANIFEST: &[u8] = br#"{
        "version": 1,
        "title": "Project",
        "default_scene": "workshop",
        "scenes": [{
            "id": "workshop",
            "title": "Workshop",
            "background": [0, 0, 0],
            "geometry": {
                "type": "entities",
                "entities": [
                    {"id": "assembly", "name": "Assembly"},
                    {"id": "part", "name": "Part", "parent": "assembly"}
                ]
            }
        }]
    }"#;

    fn edited_document() -> Result<(tempfile::TempDir, Document, EditSession)> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("project.json"), MANIFEST)?;
        let (document, mut session) = Document::load(root.path())?;
        session.execute(EditCommand::SetEntityTransform {
            scene: "workshop".into(),
            entity: "part".into(),
            transform: EntityTransform {
                translation: [1.0, 2.0, 3.0],
                ..EntityTransform::default()
            },
        })?;
        Ok((root, document, session))
    }

    fn split_document() -> Result<(tempfile::TempDir, PathBuf)> {
        let root = tempfile::tempdir()?;
        let session = EditSession::read_manifest(MANIFEST)?;
        let prepared = session.prepare_manifest(root.path(), Some(&SceneDocuments::default()))?;
        let manifest = root.path().join("project.json");
        install_copy(&manifest, prepared.bytes())?;
        prepared.commit();
        Ok((root, manifest))
    }

    fn scene_file(index: &Path) -> Result<PathBuf> {
        let document: serde_json::Value = serde_json::from_slice(&fs::read(index)?)?;
        Ok(index
            .parent()
            .unwrap()
            .join(document["scene_files"][0]["path"].as_str().unwrap()))
    }

    #[test]
    fn split_scene_save_as_installs_an_independent_index_and_reuses_unchanged_files_on_save()
    -> Result<()> {
        let (root, original) = split_document()?;
        let original_file = scene_file(&original)?;
        let original_bytes = fs::read(&original_file)?;
        let (mut doc, mut session) = Document::load(&original)?;
        session.execute(EditCommand::SetSceneTitle {
            scene: "workshop".into(),
            title: "Changed".into(),
        })?;
        let alternate = root.path().join("alternate.json");
        doc.save_as(&mut session, &alternate)?;
        let alternate_file = scene_file(&alternate)?;
        assert_ne!(alternate_file, original_file);
        assert_eq!(fs::read(&original_file)?, original_bytes);
        assert_eq!(
            Document::load(&alternate)?.1.project().scenes[0].title,
            "Changed"
        );
        assert_eq!(
            Document::load(&original)?.1.project().scenes[0].title,
            "Workshop"
        );
        session.execute(EditCommand::SetProjectTitle {
            title: "New index title".into(),
        })?;
        doc.save(&mut session)?;
        assert_eq!(scene_file(&alternate)?, alternate_file);
        assert_eq!(
            Document::load(&alternate)?.1.project().title,
            "New index title"
        );
        Ok(())
    }

    #[test]
    fn split_scene_failed_publish_and_external_edits_preserve_the_old_project() -> Result<()> {
        let (root, original) = split_document()?;
        let old_index = fs::read(&original)?;
        let old_file = scene_file(&original)?;
        let (mut doc, mut session) = Document::load(&original)?;
        session.execute(EditCommand::SetSceneTitle {
            scene: "workshop".into(),
            title: "Draft".into(),
        })?;
        doc.write_draft(&session)?;
        let occupied = root.path().join("occupied.json");
        fs::write(&occupied, b"other project")?;
        assert!(doc.save_as(&mut session, &occupied).is_err());
        assert_eq!(fs::read(&occupied)?, b"other project");
        assert_eq!(fs::read(&original)?, old_index);
        assert_eq!(fs::read_dir(root.path().join("scenes"))?.count(), 1);
        assert_eq!(
            Document::load(&original)?.1.project().scenes[0].title,
            "Workshop"
        );
        assert!(session.is_dirty());

        let external = fs::read_to_string(&old_file)?.replace("Workshop", "External");
        fs::write(&old_file, &external)?;
        assert!(format!("{:#}", doc.save(&mut session).unwrap_err()).contains("changed on disk"));
        assert_eq!(fs::read_to_string(&old_file)?, external);
        let (reopened, mut clean) = Document::load(&original)?;
        assert_eq!(clean.project().scenes[0].title, "External");
        assert!(
            reopened
                .restore_draft(&mut clean)
                .unwrap_err()
                .to_string()
                .contains("older version")
        );
        let rescue = root.path().join("rescue.json");
        doc.save_as(&mut session, &rescue)?;
        assert_eq!(
            Document::load(&rescue)?.1.project().scenes[0].title,
            "Draft"
        );
        assert_eq!(fs::read(&original)?, old_index);
        Ok(())
    }

    #[test]
    fn save_reopens_with_hierarchy_and_updates_saved_revision() -> Result<()> {
        let (root, mut document, mut session) = edited_document()?;
        assert!(session.is_dirty());
        document.save(&mut session)?;
        assert!(!session.is_dirty());
        let (_, reopened) = Document::load(root.path())?;
        let hierarchy = reopened.project().scenes[0].entities().unwrap();
        let entity = &hierarchy.entities[1];
        assert_eq!(entity.id, "part");
        assert_eq!(entity.parent.as_deref(), Some("assembly"));
        assert_eq!(entity.transform.translation, [1.0, 2.0, 3.0]);

        session.execute(EditCommand::Undo {})?;
        assert!(session.is_dirty());
        session.execute(EditCommand::Redo {})?;
        assert!(!session.is_dirty());
        session.execute(EditCommand::SetProjectTitle {
            title: "Saved again".into(),
        })?;
        document.save(&mut session)?;
        assert!(!session.is_dirty());
        assert_eq!(
            EditSession::load(root.path())?.project().title,
            "Saved again"
        );
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn save_as_switches_the_active_manifest_and_preserves_the_original() -> Result<()> {
        let (root, mut document, mut session) = edited_document()?;
        let original = root.path().join("project.json");
        let alternate = root.path().join("alternate.json");
        document.save_as(&mut session, &alternate)?;
        assert_eq!(document.path(), alternate);
        assert!(!session.is_dirty());
        assert_eq!(fs::read(&original)?, MANIFEST);
        session.execute(EditCommand::SetProjectTitle {
            title: "Alternate".into(),
        })?;
        document.save(&mut session)?;
        assert_eq!(Document::load(&alternate)?.1.project().title, "Alternate");
        assert_eq!(Document::load(&original)?.1.project().title, "Project");
        assert!(document.save_as(&mut session, &original).is_err());
        assert_eq!(document.path(), alternate);
        assert_eq!(fs::read(&original)?, MANIFEST);
        Ok(())
    }

    #[test]
    fn recovery_restores_an_unsaved_revision_and_rejects_an_older_source() -> Result<()> {
        let (root, document, edited) = edited_document()?;
        document.write_draft(&edited)?;
        assert_eq!(fs::read(root.path().join("project.json"))?, MANIFEST);
        let (mut document, mut session) = Document::load(root.path())?;
        document.restore_draft(&mut session)?;
        assert!(session.is_dirty());
        assert_eq!(session.manifest_json()?, edited.manifest_json()?);
        document.save(&mut session)?;
        let saved = session.manifest_json()?;
        assert!(document.restore_draft(&mut session).is_err());
        assert_eq!(session.manifest_json()?, saved);
        assert!(!session.is_dirty());
        Ok(())
    }

    #[test]
    fn save_preserves_external_changes_and_refuses_deleted_manifest() -> Result<()> {
        let (root, mut document, mut session) = edited_document()?;
        let path = root.path().join("project.json");
        let mut external = MANIFEST.to_vec();
        external.push(b'\n');
        fs::write(&path, &external)?;
        let error = document.save(&mut session).unwrap_err();
        assert!(error.to_string().contains("changed on disk"));
        assert!(session.is_dirty());
        assert_eq!(session.saved_revision(), 0);
        assert_eq!(fs::read(&path)?, external);
        assert_eq!(fs::read_dir(root.path())?.count(), 1);

        fs::remove_file(&path)?;
        let error = document.save(&mut session).unwrap_err();
        assert!(error.to_string().contains("changed on disk"));
        assert!(session.is_dirty());
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn save_rejects_an_active_transaction() -> Result<()> {
        let (root, mut document, mut session) = edited_document()?;
        session.begin_transaction()?;
        session.preview_transaction([EditCommand::SetProjectTitle {
            title: "Preview".into(),
        }])?;
        assert!(document.save(&mut session).is_err());
        assert!(session.has_active_transaction());
        assert!(session.is_dirty());
        assert_eq!(session.project().title, "Preview");
        assert_eq!(fs::read(root.path().join("project.json"))?, MANIFEST);
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn save_preserves_the_manifest_symlink_and_refuses_a_retarget() -> Result<()> {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir()?;
        let manifest = root.path().join("project.json");
        let first = root.path().join("first.json");
        fs::write(&first, MANIFEST)?;
        symlink(&first, &manifest)?;
        let (mut document, mut session) = Document::load(root.path())?;
        session.execute(EditCommand::SetProjectTitle {
            title: "First edit".into(),
        })?;
        document.save(&mut session)?;
        assert_eq!(fs::read_link(&manifest)?, first);
        assert_eq!(
            EditSession::load(root.path())?.project().title,
            "First edit"
        );

        let second = root.path().join("second.json");
        fs::copy(&first, &second)?;
        fs::remove_file(&manifest)?;
        symlink(&second, &manifest)?;
        session.execute(EditCommand::SetProjectTitle {
            title: "Second edit".into(),
        })?;
        assert!(document.save(&mut session).is_err());
        assert!(session.is_dirty());
        assert_eq!(fs::read(&second)?, fs::read(&first)?);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn blocked_replacement_preserves_old_manifest_and_can_retry() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;

        let (root, mut document, mut session) = edited_document()?;
        let path = root.path().join("project.json");
        const FILE_SHARE_READ: u32 = 1;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        let error = document.save(&mut session).unwrap_err();
        assert!(error.to_string().starts_with("replace "));
        assert!(session.is_dirty());
        assert_eq!(session.saved_revision(), 0);
        assert_eq!(fs::read(&path)?, MANIFEST);
        assert_eq!(fs::read_dir(root.path())?.count(), 1);

        drop(held);
        document.save(&mut session)?;
        assert!(!session.is_dirty());
        assert_ne!(fs::read(&path)?, MANIFEST);
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }
}
