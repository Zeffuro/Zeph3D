use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::Kind;

const FILE: &str = "script-snippets.json";
const LOCK: &str = "script-snippets.lock";
const VERSION: u32 = 1;
const MAX_ENTRIES: usize = 128;
const MAX_BYTES: usize = 1024 * 1024;
pub(super) const MAX_NAME_CHARS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snippet {
    pub name: String,
    pub language: Kind,
    pub source: String,
}

impl Snippet {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.is_empty()
                && self.name == self.name.trim()
                && self.name.chars().count() <= MAX_NAME_CHARS
                && !self.name.chars().any(char::is_control),
            "Enter a snippet name of 1–64 characters"
        );
        ensure!(!self.source.trim().is_empty(), "Select some code to save");
        ensure!(
            self.source.len() <= zeph_asset::MAX_SCRIPT_SOURCE_BYTES,
            "A snippet cannot exceed 64 KiB"
        );
        ensure!(
            !self.source.contains('\0'),
            "The selection contains a NUL byte"
        );
        Ok(())
    }

    fn key(&self) -> (Kind, String) {
        (self.language, self.name.to_lowercase())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    version: u32,
    snippets: Vec<Snippet>,
}

#[derive(Default)]
pub(super) struct Store {
    pub directory: Option<PathBuf>,
}

impl Store {
    pub fn load(&self) -> Result<Vec<Snippet>> {
        read(self.directory()?).context("Read personal snippets")
    }

    pub fn add(&self, snippet: Snippet) -> Result<Vec<Snippet>> {
        snippet.validate()?;
        self.update(|items| {
            let key = snippet.key();
            ensure!(
                items.iter().all(|item| item.key() != key),
                "A {} snippet named {:?} already exists",
                snippet.language.name(),
                snippet.name
            );
            items.push(snippet);
            Ok(())
        })
    }

    pub fn remove(&self, snippet: &Snippet) -> Result<Vec<Snippet>> {
        self.update(|items| {
            let index = items
                .iter()
                .position(|item| item == snippet)
                .context("This snippet changed in another editor. Reopen Personal snippets.")?;
            items.remove(index);
            Ok(())
        })
    }

    fn directory(&self) -> Result<&Path> {
        self.directory
            .as_deref()
            .context("Personal snippets need an editor state directory")
    }

    fn update(&self, change: impl FnOnce(&mut Vec<Snippet>) -> Result<()>) -> Result<Vec<Snippet>> {
        let directory = self.directory()?;
        fs::create_dir_all(directory).context("Create the editor state directory")?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(LOCK))
            .context("Open the personal snippets lock")?;
        lock.try_lock()
            .context("Personal snippets are being updated in another editor")?;
        let mut snippets = read(directory).context("Read personal snippets before saving")?;
        change(&mut snippets)?;
        ensure!(
            snippets.len() <= MAX_ENTRIES,
            "The library holds at most {MAX_ENTRIES} snippets"
        );
        snippets.sort_by_cached_key(Snippet::key);
        let contents = Library {
            version: VERSION,
            snippets,
        };
        let bytes = serde_json::to_vec(&contents)?;
        ensure!(
            bytes.len() <= MAX_BYTES,
            "The personal snippet library exceeds 1 MiB"
        );
        let mut stage = tempfile::NamedTempFile::new_in(directory)
            .context("Create a temporary personal snippet file")?;
        stage.write_all(&bytes).context("Write personal snippets")?;
        stage
            .as_file()
            .sync_all()
            .context("Flush personal snippets")?;
        stage
            .persist(directory.join(FILE))
            .map_err(|error| error.error)
            .context("Replace the personal snippet library")?;
        Ok(contents.snippets)
    }
}

fn read(directory: &Path) -> Result<Vec<Snippet>> {
    let path = directory.join(FILE);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("Open {}", path.display())),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_BYTES,
        "The personal snippet library exceeds 1 MiB"
    );
    let mut library: Library =
        serde_json::from_slice(&bytes).context("Invalid personal snippet library")?;
    ensure!(
        library.version == VERSION,
        "Unsupported personal snippet library version"
    );
    ensure!(
        library.snippets.len() <= MAX_ENTRIES,
        "Too many personal snippets"
    );
    let mut keys = BTreeSet::new();
    for snippet in &library.snippets {
        snippet.validate()?;
        ensure!(
            keys.insert(snippet.key()),
            "Duplicate personal snippet name"
        );
    }
    library.snippets.sort_by_cached_key(Snippet::key);
    Ok(library.snippets)
}
