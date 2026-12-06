use crate::{
    PreparedManifest, SceneDocuments, editing::EditSession, is_project_descriptor,
    project_manifest_path,
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{self, Path, PathBuf},
    time::SystemTime,
};

pub struct ProjectDocument {
    manifest: PathBuf,
    target: PathBuf,
    root_identity: PathBuf,
    saved_bytes: Vec<u8>,
    saved_modified: Option<SystemTime>,
    scenes: SceneDocuments,
}

impl ProjectDocument {
    pub fn load(path: &Path) -> Result<(Self, EditSession)> {
        Self::load_with_progress(path, |_| {})
    }

    pub fn load_with_progress(
        path: &Path,
        mut progress: impl FnMut(&'static str),
    ) -> Result<(Self, EditSession)> {
        progress("Reading project manifest");
        let manifest = project_manifest_path(&path::absolute(path)?);
        let (target, saved_bytes) = read_manifest(&manifest)?;
        let saved_modified = modified(&target);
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
            saved_modified,
            scenes,
        };
        document
            .check_source()
            .context("project manifest changed while opening, reopen the project")?;
        Ok((document, session))
    }

    pub fn root(&self) -> &Path {
        self.manifest
            .parent()
            .expect("loaded manifest has a parent")
    }

    pub fn path(&self) -> &Path {
        &self.manifest
    }

    pub fn same_source(&self, other: &Self) -> bool {
        self.target == other.target
    }

    pub fn source_path(&self) -> &Path {
        &self.target
    }

    pub fn project_root_identity(&self) -> &Path {
        &self.root_identity
    }

    pub fn source_fingerprint(&self) -> String {
        self.scenes
            .fingerprint(&self.saved_bytes)
            .to_hex()
            .to_string()
    }

    pub fn source_modified(&self) -> Option<SystemTime> {
        self.saved_modified
    }

    pub fn save_as(&mut self, session: &mut EditSession, path: &Path) -> Result<()> {
        let manifest = path::absolute(path)?;
        if manifest == self.manifest {
            return self.save(session);
        }
        let (target, prepared) = self.install_project_copy(session, &manifest)?;
        self.manifest = manifest;
        self.target = target;
        self.saved_modified = modified(&self.target);
        (self.saved_bytes, self.scenes) = prepared.commit();
        session.mark_saved()
    }

    pub fn save_copy(&self, session: &EditSession, path: &Path) -> Result<()> {
        let (_, prepared) = self.install_project_copy(session, &path::absolute(path)?)?;
        prepared.commit();
        Ok(())
    }

    fn install_project_copy(
        &self,
        session: &EditSession,
        manifest: &Path,
    ) -> Result<(PathBuf, PreparedManifest)> {
        ensure!(
            !session.has_active_transaction(),
            "finish or cancel the active edit before saving"
        );
        let directory = manifest.parent().context("manifest has no directory")?;
        self.check_root_identity()?;
        let root = &self.root_identity;
        ensure!(
            fs::canonicalize(directory).context("resolve destination directory")? == *root,
            "Save As requires a manifest in the current project directory"
        );
        ensure!(
            is_project_manifest_name(manifest),
            "Save As requires a .zephproject or .json filename"
        );
        let filename = manifest.file_name().context("manifest has no filename")?;
        let target = root.join(filename);
        session.validate_runtime_ui_sources(root)?;
        let independent = SceneDocuments::default();
        let split = self.scenes.is_split() || is_project_descriptor(manifest);
        let prepared = session.prepare_manifest(root, split.then_some(&independent))?;
        install_copy(&target, prepared.bytes())?;
        Ok((target, prepared))
    }

    pub fn save(&mut self, session: &mut EditSession) -> Result<()> {
        ensure!(
            !session.has_active_transaction(),
            "finish or cancel the active edit before saving"
        );
        self.check_root_identity()?;
        session.validate_runtime_ui_sources(&self.root_identity)?;
        if self.scenes.is_split() {
            self.check_source()
                .context("project changed on disk, reopen the project or use Save Copy")?;
        }
        let prepared = session.prepare_manifest(
            &self.root_identity,
            self.scenes.is_split().then_some(&self.scenes),
        )?;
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
        self.saved_modified = modified(&self.target);
        (self.saved_bytes, self.scenes) = prepared.commit();
        session.mark_saved()
    }

    pub fn check_source(&self) -> Result<()> {
        self.check_root_identity()?;
        let (target, bytes) = read_manifest(&self.manifest)?;
        ensure!(
            target == self.target && bytes == self.saved_bytes,
            "{} differs from the loaded manifest",
            self.manifest.display()
        );
        self.scenes.check(&self.root_identity)
    }

    fn check_root_identity(&self) -> Result<()> {
        ensure!(
            fs::canonicalize(self.root()).context("resolve project directory")?
                == self.root_identity,
            "project directory changed on disk; reopen the project"
        );
        Ok(())
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
}

fn is_project_manifest_name(path: &Path) -> bool {
    is_project_descriptor(path)
        || path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

pub fn install_copy(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("create temporary manifest in {}", parent.display()))?;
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
