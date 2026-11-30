use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use super::super::{index::Stamp, jobs::JobProgress};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Directory,
    File(Stamp),
}

pub(super) struct StagedTree {
    scratch: tempfile::TempDir,
    original: BTreeMap<PathBuf, Entry>,
}

impl StagedTree {
    pub fn build(
        root: &Path,
        replacements: &BTreeSet<PathBuf>,
        progress: &JobProgress,
    ) -> Result<Self> {
        let live = root.join("assets");
        let mut original = inventory(&live, progress)?;
        let scratch = tempfile::Builder::new()
            .prefix(".zeph-reimport-")
            .tempdir_in(root)?;
        let staged = scratch.path().join("assets");
        fs::create_dir(&staged)?;
        for (relative, entry) in &mut original {
            progress.check()?;
            let source = live.join(relative);
            let destination = staged.join(relative);
            if *entry == Entry::Directory {
                fs::create_dir(&destination)?;
            } else if !replacements.contains(relative) {
                fs::hard_link(&source, &destination)
                    .with_context(|| format!("stage asset {}", source.display()))?;
                let stamp = file_stamp(&destination)?;
                ensure!(
                    stamp == file_stamp(&source)?,
                    "Asset {} changed while staging",
                    source.display()
                );
                *entry = Entry::File(stamp);
            }
        }
        // Linking changes Unix ctime, including for any aliases already visited.
        #[cfg(unix)]
        for (relative, entry) in &mut original {
            if matches!(entry, Entry::File(_)) && !replacements.contains(relative) {
                let source = live.join(relative);
                let stamp = file_stamp(&staged.join(relative))?;
                ensure!(
                    stamp == file_stamp(&source)?,
                    "Asset {} changed while staging",
                    source.display()
                );
                *entry = Entry::File(stamp);
            }
        }
        Ok(Self { scratch, original })
    }

    pub fn assets(&self) -> PathBuf {
        self.scratch.path().join("assets")
    }

    pub fn install(self, root: &Path, progress: &JobProgress) -> Result<Option<PathBuf>> {
        let live = root.join("assets");
        ensure!(
            inventory(&live, progress)? == self.original,
            "Assets changed while staging reimport. Retry."
        );
        let old = self.assets();
        zeph_fs::exchange_directories(&old, &live, &self.scratch.path().join("exchange"))
            .context("publish reimported assets atomically")?;
        if !inventory(&old, progress).is_ok_and(|entries| entries == self.original) {
            return Ok(Some(self.scratch.keep().join("assets")));
        }
        Ok(self.scratch.close().err().map(|_| old))
    }
}

fn inventory(root: &Path, progress: &JobProgress) -> Result<BTreeMap<PathBuf, Entry>> {
    ensure!(
        root.symlink_metadata()?.is_dir() && root.canonicalize()? == root,
        "{} must be an ordinary assets directory",
        root.display()
    );
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            progress.check()?;
            let entry = entry?;
            let path = entry.path();
            let metadata = path.symlink_metadata()?;
            ensure!(
                !is_link(&metadata) && (metadata.is_dir() || metadata.is_file()),
                "Asset {} is outside the ordinary asset tree",
                path.display()
            );
            let value = if metadata.is_dir() {
                pending.push(path.clone());
                Entry::Directory
            } else {
                Entry::File(Stamp::new(&metadata))
            };
            entries.insert(path.strip_prefix(root)?.to_owned(), value);
        }
    }
    Ok(entries)
}

fn file_stamp(path: &Path) -> Result<Stamp> {
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_file() && !is_link(&metadata),
        "Asset {} is not an ordinary file",
        path.display()
    );
    Ok(Stamp::new(&metadata))
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

#[cfg(all(test, any(windows, target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn source_reimport_tree_publishes_all_replacements_and_preserves_a_concurrent_addition()
    -> Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path().canonicalize()?;
        let live = root.join("assets");
        fs::create_dir_all(live.join("mesh"))?;
        for name in ["mesh/first.zasset", "mesh/second.zasset", "other.txt"] {
            fs::write(live.join(name), b"prior")?;
        }
        let retained = live.join("other.txt");
        let alias = live.join("retained-alias.txt");
        fs::hard_link(&retained, &alias)?;
        let progress = JobProgress::default();
        let replacements =
            BTreeSet::from(["mesh/first.zasset".into(), "mesh/second.zasset".into()]);
        let prepare = || -> Result<_> {
            let stage = StagedTree::build(&root, &replacements, &progress)?;
            for name in &replacements {
                fs::write(stage.assets().join(name), b"replacement")?;
            }
            Ok(stage)
        };
        let stage = prepare()?;
        fs::write(live.join("external.txt"), b"external")?;
        assert!(stage.install(&root, &progress).is_err());
        for name in &replacements {
            assert_eq!(fs::read(live.join(name))?, b"prior");
        }

        let stage = prepare()?;
        fs::remove_file(&alias)?;
        fs::write(&alias, b"concurrent replacement")?;
        assert!(stage.install(&root, &progress).is_err());
        for name in &replacements {
            assert_eq!(fs::read(live.join(name))?, b"prior");
        }
        assert_eq!(fs::read(&retained)?, b"prior");
        assert_eq!(fs::read(&alias)?, b"concurrent replacement");
        fs::remove_file(&alias)?;
        fs::hard_link(&retained, &alias)?;

        let stage = prepare()?;
        assert_eq!(stage.install(&root, &progress)?, None);
        for name in &replacements {
            assert_eq!(fs::read(live.join(name))?, b"replacement");
        }
        assert_eq!(fs::read(&retained)?, b"prior");
        assert_eq!(fs::read(&alias)?, b"prior");
        assert_eq!(fs::read(live.join("external.txt"))?, b"external");
        assert_eq!(fs::read_dir(root)?.count(), 1);
        fs::write(&alias, b"still linked")?;
        assert_eq!(fs::read(&retained)?, b"still linked");
        Ok(())
    }
}
