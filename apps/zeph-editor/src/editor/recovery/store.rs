use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use zeph_render::{Project, editing::EditSession};

use crate::editor::Document;

pub(super) mod legacy;
#[cfg(test)]
mod tests;

pub(super) const MAX_FILES: usize = 12;
pub(super) const MAX_STORAGE: u64 = 24 * 1024 * 1024;
pub(super) const MAX_SNAPSHOT: u64 = 4 * 1024 * 1024;
const VERSION: u32 = 1;
const PREFIX: &str = "snapshot-";
const MANUAL_PREFIX: &str = "manual-";
const STAGE_PREFIX: &str = "snapshot-stage-v1-";
const STAGE_SUFFIX: &str = ".tmp";
const STAGE_RANDOM_LEN: usize = 12;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot<M = serde_json::Value> {
    version: u32,
    source: PathBuf,
    base_hash: String,
    pub base_modified: Option<SystemTime>,
    pub created: SystemTime,
    pub manifest: M,
}

impl Snapshot<Box<RawValue>> {
    pub fn from_session(document: &Document, session: &EditSession) -> Result<Self> {
        Self::capture(document, session)?.validate()
    }

    pub fn capture(document: &Document, session: &EditSession) -> Result<Self> {
        ensure!(
            session.is_dirty() && !session.has_active_transaction(),
            "Recovery requires committed unsaved edits"
        );
        Ok(Self {
            version: VERSION,
            source: document.source_path().to_owned(),
            base_hash: document.source_fingerprint(),
            base_modified: document.source_modified(),
            created: SystemTime::now(),
            manifest: to_raw_value(session.project())?,
        })
    }

    fn validate(mut self) -> Result<Self> {
        Project::read_manifest_bytes(self.manifest.get().as_bytes())
            .context("validate serialized project manifest")?;
        // The V1 Value reader treats this key specially inside opaque component data.
        if self
            .manifest
            .get()
            .contains(r#""$serde_json::private::RawValue":"#)
        {
            let value: serde_json::Value = serde_json::from_str(self.manifest.get())?;
            self.manifest = to_raw_value(&value)?;
        }
        Ok(self)
    }

    pub fn prepare(self) -> Result<PreparedSnapshot> {
        self.validate()?.encode()
    }
}

impl<M: Serialize> Snapshot<M> {
    fn encode(&self) -> Result<PreparedSnapshot> {
        Ok(PreparedSnapshot {
            created: self.created,
            bytes: self.bytes()?,
        })
    }

    fn bytes(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() as u64 <= MAX_SNAPSHOT,
            "Recovery copy exceeds 4 MiB"
        );
        Ok(bytes)
    }
}

pub(super) struct PreparedSnapshot {
    created: SystemTime,
    bytes: Vec<u8>,
}

impl Snapshot {
    pub fn matches_source(&self, document: &Document) -> bool {
        self.source == document.source_path() && self.base_hash == document.source_fingerprint()
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let snapshot: Self = serde_json::from_slice(bytes)?;
        ensure!(
            snapshot.version == VERSION,
            "Unsupported recovery copy version"
        );
        Ok(snapshot)
    }

    fn display_title(bytes: &[u8]) -> Option<String> {
        #[derive(Deserialize)]
        struct Draft {
            version: u32,
            manifest: Manifest,
        }
        #[derive(Deserialize)]
        struct Manifest {
            title: String,
        }
        let draft: Draft = serde_json::from_slice(bytes).ok()?;
        if draft.version != VERSION {
            return None;
        }
        let mut chars = draft.manifest.title.trim().chars();
        let mut title: String = chars
            .by_ref()
            .take(80)
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        if chars.next().is_some() {
            title.push('…');
        }
        (!title.trim().is_empty()).then_some(title)
    }
}

struct Entry {
    path: PathBuf,
    modified: SystemTime,
    bytes: u64,
}

pub(super) struct AvailableCopy {
    pub path: PathBuf,
    pub modified: SystemTime,
    pub fingerprint: Option<blake3::Hash>,
    pub manual: bool,
    pub title: Option<String>,
}

#[derive(Default)]
pub(super) struct AvailableCopies {
    pub entries: Vec<AvailableCopy>,
    pub error: Option<anyhow::Error>,
}

#[derive(Clone)]
pub(super) struct OwnedCopy {
    path: PathBuf,
    _lock: Arc<File>,
}

impl OwnedCopy {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub(super) struct RetainedCopy {
    path: PathBuf,
    fingerprint: blake3::Hash,
}

impl RetainedCopy {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub(super) struct Store {
    directory: PathBuf,
    key: String,
}

enum CopyKind {
    Timed,
    Manual,
}

struct StoreLock {
    _file: File,
}

#[derive(Default)]
struct StoreContents {
    copies: Vec<Entry>,
    stages: Vec<Entry>,
}

impl StoreContents {
    fn usage(&self) -> (usize, u64) {
        (
            self.copies.len() + self.stages.len(),
            self.copies
                .iter()
                .chain(&self.stages)
                .map(|entry| entry.bytes)
                .fold(0, u64::saturating_add),
        )
    }

    fn remove_abandoned_stages(&mut self, _lock: &StoreLock) -> Result<()> {
        let mut failure = None;
        self.stages.retain(|stage| {
            if let Err(error) = remove_file(&stage.path) {
                failure.get_or_insert_with(|| {
                    anyhow::Error::from(error).context(format!(
                        "Remove abandoned recovery stage {}",
                        stage.path.display()
                    ))
                });
                return true;
            }
            false
        });
        failure.map_or(Ok(()), Err)
    }
}

impl Store {
    pub fn new(state_directory: &Path, document: &Document) -> Self {
        let key = blake3::hash(document.source_path().as_os_str().as_encoded_bytes()).to_hex();
        Self {
            directory: state_directory.join("recovery-v1"),
            key: format!("{PREFIX}{key}-"),
        }
    }

    pub fn available(&self) -> Result<AvailableCopies> {
        let contents = self.contents()?;
        if contents.copies.is_empty() && contents.stages.is_empty() {
            return Ok(AvailableCopies::default());
        }
        let lock = self.try_lock()?;
        let mut contents = self.contents()?;
        let mut available = AvailableCopies {
            error: contents.remove_abandoned_stages(&lock).err(),
            ..Default::default()
        };
        for entry in contents.copies.into_iter().rev() {
            if !entry
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&self.key))
                || !entry.path.is_file()
            {
                continue;
            }
            match self.try_claim(&entry.path) {
                Ok(Some(copy)) => {
                    // Keep unreadable copies selectable so the preview can show the read error.
                    let bytes = self.read_bytes(copy.path()).ok();
                    available.entries.push(AvailableCopy {
                        manual: self.is_manual_copy(&entry.path),
                        path: entry.path,
                        modified: entry.modified,
                        fingerprint: bytes.as_deref().map(blake3::hash),
                        title: bytes.as_deref().and_then(Snapshot::display_title),
                    });
                }
                Ok(None) => {}
                Err(error) => {
                    available.error.get_or_insert_with(|| {
                        error.context(format!("Read recovery copy {}", entry.path.display()))
                    });
                }
            }
        }
        Ok(available)
    }

    pub fn usage(&self) -> Result<(usize, u64)> {
        Ok(self.contents()?.usage())
    }

    pub fn has_manual_copy(&self) -> Result<bool> {
        Ok(self
            .contents()?
            .copies
            .iter()
            .any(|entry| self.is_manual_copy(&entry.path)))
    }

    pub fn is_manual_copy(&self, path: &Path) -> bool {
        path.file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(&self.key))
            .is_some_and(|suffix| suffix.starts_with(MANUAL_PREFIX))
    }

    #[cfg(test)]
    pub fn write(
        &self,
        snapshot: &Snapshot<impl Serialize>,
        previous: Option<&OwnedCopy>,
    ) -> Result<OwnedCopy> {
        self.publish(snapshot.encode()?, previous)
    }

    pub fn publish(
        &self,
        snapshot: PreparedSnapshot,
        previous: Option<&OwnedCopy>,
    ) -> Result<OwnedCopy> {
        if let Some(previous) = previous {
            self.check_path(previous.path())?;
        }
        let lock = self.try_lock()?;
        self.write_with_lock(
            &lock,
            snapshot.created,
            &snapshot.bytes,
            previous,
            CopyKind::Timed,
        )
    }

    pub fn write_retained(
        &self,
        snapshot: &Snapshot<impl Serialize>,
        previous: Option<&RetainedCopy>,
    ) -> Result<RetainedCopy> {
        let bytes = snapshot.bytes()?;
        let lock = self.try_lock()?;
        let current = match previous {
            Some(previous) => {
                self.check_path(&previous.path)?;
                if previous.path.try_exists()? {
                    self.try_claim(&previous.path)?
                } else {
                    None
                }
            }
            None => None,
        };
        let replace = current.as_ref().zip(previous).and_then(|(copy, previous)| {
            self.read_bytes(copy.path())
                .is_ok_and(|bytes| blake3::hash(&bytes) == previous.fingerprint)
                .then_some(copy)
        });
        let copy =
            self.write_with_lock(&lock, snapshot.created, &bytes, replace, CopyKind::Manual)?;
        Ok(RetainedCopy {
            path: copy.path().to_owned(),
            fingerprint: blake3::hash(&bytes),
        })
    }

    fn write_with_lock(
        &self,
        lock: &StoreLock,
        created: SystemTime,
        bytes: &[u8],
        previous: Option<&OwnedCopy>,
        kind: CopyKind,
    ) -> Result<OwnedCopy> {
        let mut contents = self.contents()?;
        contents.remove_abandoned_stages(lock)?;
        let (count, occupied) = contents.usage();
        if count > MAX_FILES || occupied > MAX_STORAGE {
            // An interruption may have left the completed publication in the write reserve.
            for copy in self.plan_retirement(&contents.copies, 0, None, previous)? {
                self.remove_locked(&copy)?;
            }
            contents = self.contents()?;
        }
        let retire = self.plan_retirement(&contents.copies, bytes.len() as u64, previous, None)?;
        let owned = self.write_locked(lock, created, bytes, previous, kind)?;
        for copy in &retire {
            self.remove_locked(copy)?;
        }
        Ok(owned)
    }

    pub fn claim_for_restore(
        &self,
        snapshot: &Snapshot,
        source: &Path,
        fingerprint: blake3::Hash,
    ) -> Result<OwnedCopy> {
        let lock = self.try_lock()?;
        let (source, bytes) = self.claim_unchanged(source, fingerprint)?;
        let mut contents = self.contents()?;
        if contents.remove_abandoned_stages(&lock).is_err() {
            return Ok(source);
        }
        let (count, occupied) = contents.usage();
        if count >= MAX_FILES || occupied.saturating_add(bytes.len() as u64) > MAX_STORAGE {
            // Restoring an existing copy must not evict another draft.
            return Ok(source);
        }
        self.write_locked(&lock, snapshot.created, &bytes, None, CopyKind::Timed)
    }

    pub fn claim_retained_for_restore(
        &self,
        path: &Path,
        fingerprint: blake3::Hash,
    ) -> Result<OwnedCopy> {
        let _lock = self.try_lock()?;
        self.claim_unchanged(path, fingerprint)
            .map(|(copy, _)| copy)
    }

    fn claim_unchanged(
        &self,
        path: &Path,
        fingerprint: blake3::Hash,
    ) -> Result<(OwnedCopy, Vec<u8>)> {
        self.check_path(path)?;
        ensure!(path.is_file(), "The recovery copy is no longer available");
        let copy = self.claim(path)?;
        let bytes = self.read_bytes(copy.path())?;
        ensure!(
            blake3::hash(&bytes) == fingerprint,
            "The recovery copy changed before it could be restored"
        );
        Ok((copy, bytes))
    }

    fn write_locked(
        &self,
        _lock: &StoreLock,
        created: SystemTime,
        bytes: &[u8],
        previous: Option<&OwnedCopy>,
        kind: CopyKind,
    ) -> Result<OwnedCopy> {
        // tempfile passes Windows rename paths directly to Win32.
        let directory = self.directory.canonicalize()?;
        let mut stage = create_stage(&directory)?;
        stage.write_all(bytes)?;
        stage.as_file().sync_all()?;
        if let Some(previous) = previous {
            let name = previous
                .path()
                .file_name()
                .context("Missing recovery copy name")?;
            finish_stage(stage.persist(directory.join(name)))?;
            return Ok(previous.clone());
        }
        let unique = stage
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(stage_id)
            .context("Invalid recovery stage name")?;
        let timestamp = created
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let kind_prefix = match kind {
            CopyKind::Timed => "",
            CopyKind::Manual => MANUAL_PREFIX,
        };
        let name = format!("{}{kind_prefix}{timestamp:032}-{unique}.json", self.key);
        let path = self.directory.join(&name);
        finish_stage(stage.persist_noclobber(directory.join(name)))?;
        self.claim(&path)
    }

    #[cfg(test)]
    pub fn read(&self, path: &Path) -> Result<Snapshot> {
        Snapshot::from_bytes(&self.read_bytes(path)?)
    }

    pub fn read_for_restore(&self, path: &Path) -> Result<(Snapshot, blake3::Hash)> {
        let bytes = self.read_bytes(path)?;
        Ok((Snapshot::from_bytes(&bytes)?, blake3::hash(&bytes)))
    }

    pub fn fingerprint(&self, path: &Path) -> Result<blake3::Hash> {
        Ok(blake3::hash(&self.read_bytes(path)?))
    }

    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>> {
        self.check_path(path)?;
        let mut bytes = Vec::new();
        File::open(path)
            .with_context(|| format!("Open recovery copy {}", path.display()))?
            .take(MAX_SNAPSHOT + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_SNAPSHOT,
            "Recovery copy exceeds 4 MiB"
        );
        Ok(bytes)
    }

    pub fn remove_if_unchanged(&self, path: &Path, fingerprint: blake3::Hash) -> Result<bool> {
        let _lock = self.try_lock()?;
        self.check_path(path)?;
        // A peer may have claimed this original copy in place at the retention limit.
        if path.try_exists()?
            && let Some(copy) = self.try_claim(path)?
            && blake3::hash(&self.read_bytes(copy.path())?) == fingerprint
        {
            self.remove_locked(&copy)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn remove_owned(&self, copy: &OwnedCopy, expected: Option<blake3::Hash>) -> Result<()> {
        let _lock = self.try_lock()?;
        self.check_path(copy.path())?;
        if let Some(expected) = expected {
            ensure!(
                self.fingerprint(copy.path())? == expected,
                "The recovery copy changed. Reopen Recovery Copies to review it."
            );
        }
        self.remove_locked(copy)
    }

    fn remove_locked(&self, copy: &OwnedCopy) -> Result<()> {
        remove_file(copy.path())
            .with_context(|| format!("Remove recovery copy {}", copy.path().display()))?;
        let _ = remove_file(&copy.path().with_extension("lock"));
        Ok(())
    }

    fn claim(&self, path: &Path) -> Result<OwnedCopy> {
        self.try_claim(path)?
            .context("The recovery copy is in use by another session")
    }

    fn try_claim(&self, path: &Path) -> Result<Option<OwnedCopy>> {
        let file = lock_file(&path.with_extension("lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(OwnedCopy {
                path: path.to_owned(),
                _lock: Arc::new(file),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    fn check_path(&self, path: &Path) -> Result<()> {
        ensure!(
            path.parent() == Some(&self.directory)
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| { name.starts_with(&self.key) && name.ends_with(".json") }),
            "Recovery copy is outside the project recovery store"
        );
        Ok(())
    }

    fn try_lock(&self) -> Result<StoreLock> {
        fs::create_dir_all(&self.directory)?;
        let file = lock_file(&self.directory.join("store.lock"))?;
        file.try_lock().context("The recovery store is in use")?;
        Ok(StoreLock { _file: file })
    }

    fn contents(&self) -> Result<StoreContents> {
        let mut contents = StoreContents::default();
        let directory = match fs::read_dir(&self.directory) {
            Ok(directory) => directory,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(contents),
            Err(error) => return Err(error.into()),
        };
        for entry in directory {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let entries = if stage_id(name).is_some() {
                &mut contents.stages
            } else if is_copy_name(name) {
                &mut contents.copies
            } else {
                continue;
            };
            if !entry.file_type()?.is_file() {
                continue;
            }
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            entries.push(Entry {
                path: entry.path(),
                bytes: metadata.len(),
                modified: metadata.modified().unwrap_or(UNIX_EPOCH),
            });
        }
        contents
            .copies
            .sort_by(|left, right| (left.modified, &left.path).cmp(&(right.modified, &right.path)));
        Ok(contents)
    }

    fn plan_retirement(
        &self,
        entries: &[Entry],
        incoming: u64,
        previous: Option<&OwnedCopy>,
        protected: Option<&OwnedCopy>,
    ) -> Result<Vec<OwnedCopy>> {
        let replacing =
            previous.and_then(|copy| entries.iter().find(|entry| entry.path == copy.path()));
        let mut total = entries
            .iter()
            .map(|entry| entry.bytes)
            .fold(incoming, u64::saturating_add);
        let mut count = entries.len() + usize::from(incoming > 0);
        if let Some(replacing) = replacing {
            total -= replacing.bytes;
            count -= 1;
        }
        let mut retired = Vec::new();
        for entry in entries {
            if count <= MAX_FILES && total <= MAX_STORAGE {
                break;
            }
            if protected.is_none_or(|copy| entry.path != copy.path())
                && previous.is_none_or(|copy| entry.path != copy.path())
                && let Some(copy) = self.try_claim(&entry.path)?
            {
                retired.push(copy);
                total -= entry.bytes;
                count -= 1;
            }
        }
        ensure!(
            count <= MAX_FILES && total <= MAX_STORAGE,
            "Recovery storage is full of copies in use"
        );
        Ok(retired)
    }
}

fn is_copy_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(key, rest)| {
            key.len() == 64
                && key.bytes().all(|byte| byte.is_ascii_hexdigit())
                && rest.ends_with(".json")
        })
}

fn create_stage(directory: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    tempfile::Builder::new()
        .prefix(STAGE_PREFIX)
        .suffix(STAGE_SUFFIX)
        .rand_bytes(STAGE_RANDOM_LEN)
        .tempfile_in(directory)
}

fn stage_id(name: &str) -> Option<&str> {
    let id = name
        .strip_prefix(STAGE_PREFIX)?
        .strip_suffix(STAGE_SUFFIX)?;
    (id.len() == STAGE_RANDOM_LEN && id.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then_some(id)
}

fn finish_stage(result: std::result::Result<File, tempfile::PersistError>) -> Result<()> {
    match result {
        Ok(_) => Ok(()),
        Err(tempfile::PersistError { error, file }) => {
            drop(file);
            Err(error.into())
        }
    }
}

fn lock_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}

fn remove_file(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
