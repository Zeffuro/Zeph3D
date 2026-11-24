use std::{
    collections::BTreeMap,
    fs::{self, File, Metadata, Permissions},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use crate::export::COPY_CHUNK;

pub(super) type Tree = BTreeMap<PathBuf, Entry>;

#[derive(Eq, PartialEq)]
pub(super) struct Entry {
    permissions: Permissions,
    file: Option<(u64, blake3::Hash)>,
}

pub(super) fn scan(
    root: &Path,
    before: Option<Tree>,
    on_poll: &mut dyn FnMut() -> Result<()>,
) -> Result<Tree> {
    let mut scan = Scan {
        root,
        remaining: before,
        baseline: Tree::new(),
        on_poll,
        buffer: vec![0; COPY_CHUNK],
    };
    scan.visit(root)?;
    if let Some((path, _)) = scan.remaining.and_then(|mut entries| entries.pop_first()) {
        anyhow::bail!("staged player removed package entry {}", path.display());
    }
    Ok(scan.baseline)
}

struct Scan<'a> {
    root: &'a Path,
    remaining: Option<Tree>,
    baseline: Tree,
    on_poll: &'a mut dyn FnMut() -> Result<()>,
    buffer: Vec<u8>,
}

impl Scan<'_> {
    fn visit(&mut self, path: &Path) -> Result<()> {
        (self.on_poll)()?;
        let relative = path
            .strip_prefix(self.root)
            .expect("path is in staging tree");
        let expected = self
            .remaining
            .as_mut()
            .map(|before| {
                before.remove(relative).with_context(|| {
                    format!("staged player added package entry {}", relative.display())
                })
            })
            .transpose()?;
        let metadata = fs::symlink_metadata(path)
            .with_context(|| format!("inspect staged package entry {}", path.display()))?;
        ensure!(
            !is_link(&metadata) && (metadata.is_dir() || metadata.is_file()),
            "staged package entry {} must be a regular file or directory",
            path.display()
        );
        let size = metadata.is_file().then_some(metadata.len());
        let permissions = metadata.permissions();
        if let Some(before) = &expected {
            ensure!(
                size == before.file.map(|(size, _)| size) && permissions == before.permissions,
                "staged player changed package entry {}",
                relative.display()
            );
        }
        let file = size
            .map(|len| self.hash_file(path, len).map(|hash| (len, hash)))
            .transpose()?;
        let actual = Entry { permissions, file };
        if let Some(before) = expected {
            ensure!(
                before == actual,
                "staged player changed package entry {}",
                relative.display()
            );
        } else {
            self.baseline.insert(relative.to_path_buf(), actual);
        }
        if metadata.is_dir() {
            let children = fs::read_dir(path)
                .with_context(|| format!("list staged package directory {}", path.display()))?;
            for entry in children {
                self.visit(&path.join(entry?.file_name()))?;
            }
        }
        Ok(())
    }

    fn hash_file(&mut self, path: &Path, size: u64) -> Result<blake3::Hash> {
        let mut file = File::open(path)
            .with_context(|| format!("open staged package entry {}", path.display()))?
            .take(size.saturating_add(1));
        let mut hasher = blake3::Hasher::new();
        let mut bytes = 0;
        loop {
            let count = match file.read(&mut self.buffer) {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                result => result
                    .with_context(|| format!("read staged package entry {}", path.display()))?,
            };
            if count == 0 {
                break;
            }
            hasher.update(&self.buffer[..count]);
            bytes += count as u64;
            (self.on_poll)()?;
        }
        ensure!(
            bytes == size,
            "staged package entry {} changed during verification",
            path.display()
        );
        Ok(hasher.finalize())
    }
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.is_symlink()
}
