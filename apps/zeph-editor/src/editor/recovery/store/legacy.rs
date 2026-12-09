use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use super::{AvailableCopy, Document, MAX_SNAPSHOT, Snapshot, VERSION};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyDraft {
    version: u32,
    source: String,
    manifest: serde_json::Value,
}

pub(in crate::editor::recovery) fn draft_path(document: &Document) -> PathBuf {
    let mut name = document.path().as_os_str().to_os_string();
    name.push(".zeph-editor-draft");
    PathBuf::from(name)
}

pub(in crate::editor::recovery) fn available(document: &Document) -> Option<AvailableCopy> {
    let path = draft_path(document);
    let metadata = fs::metadata(&path)
        .ok()
        .filter(|metadata| metadata.is_file())?;
    let fingerprint = read_bytes(&path).ok().map(|bytes| blake3::hash(&bytes));
    Some(AvailableCopy {
        path,
        modified: metadata.modified().unwrap_or(UNIX_EPOCH),
        fingerprint,
        manual: false,
        title: None,
    })
}

pub(in crate::editor::recovery) fn read(
    document: &Document,
    path: &Path,
) -> Result<(Snapshot, blake3::Hash)> {
    let bytes = read_bytes(path)?;
    let draft: LegacyDraft =
        serde_json::from_slice(&bytes).context("Read legacy recovery draft")?;
    ensure!(
        draft.version == 1,
        "Unsupported legacy recovery draft version"
    );
    let created = fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .unwrap_or(UNIX_EPOCH);
    Ok((
        Snapshot {
            version: VERSION,
            source: document.source_path().to_owned(),
            base_hash: draft.source,
            base_modified: None,
            created,
            manifest: draft.manifest,
        },
        blake3::hash(&bytes),
    ))
}

pub(in crate::editor::recovery) fn fingerprint(path: &Path) -> Result<blake3::Hash> {
    Ok(blake3::hash(&read_bytes(path)?))
}

fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .with_context(|| format!("Open legacy recovery draft {}", path.display()))?
        .take(MAX_SNAPSHOT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_SNAPSHOT,
        "Recovery draft exceeds 4 MiB"
    );
    Ok(bytes)
}
