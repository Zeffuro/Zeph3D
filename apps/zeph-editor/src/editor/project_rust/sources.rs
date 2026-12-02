use std::{
    ffi::OsStr,
    fs::{self, DirEntry, Metadata},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;

use super::source_path;

mod creation;
pub(in crate::editor) use creation::{create_module_with_source, lock_entry, module_name};

const MAX_NESTED_DIRECTORIES: usize = 12;
const MAX_SOURCES: usize = 256;
const MAX_ENTRIES: usize = 8192;

pub(in crate::editor) fn crate_candidates(root: &Path) -> impl Iterator<Item = Option<AssetId>> {
    let rust = root.join("source/rust");
    let entries = (rust.canonicalize().ok().as_ref() == Some(&rust))
        .then(|| fs::read_dir(rust).ok())
        .flatten();
    entries.into_iter().flatten().map(|entry| {
        let entry = entry.ok()?;
        if !entry.file_type().ok()?.is_dir() {
            return None;
        }
        let name = entry.file_name();
        AssetId::parse(format!("plugin/{}", name.to_str()?)).ok()
    })
}

pub(in crate::editor) fn read_source(path: &Path) -> Result<String> {
    let max = zeph_asset::MAX_SCRIPT_SOURCE_BYTES;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= max, "Script exceeds the 64 KiB source limit");
    ensure!(!bytes.contains(&0), "Script contains a NUL byte");
    String::from_utf8(bytes).context("Rust source must be UTF-8")
}

pub(in crate::editor) fn path(root: &Path, id: &AssetId, relative: &Path) -> Result<PathBuf> {
    ensure!(
        ordinary_relative_path(relative) && is_rust_source(relative),
        "Expected a crate-relative Rust source path: {}",
        relative.display()
    );
    let mut source = source_directory(root, id)?;
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        source.push(component.as_os_str());
        let metadata = checked_metadata(&source)?;
        if components.peek().is_some() {
            ensure!(
                metadata.is_dir(),
                "Not a Rust source directory: {}",
                source.display()
            );
        } else {
            ensure!(
                metadata.is_file(),
                "Not a regular Rust source file: {}",
                source.display()
            );
        }
    }
    Ok(source)
}

pub(in crate::editor) fn list(root: &Path, id: &AssetId) -> Result<Vec<PathBuf>> {
    Ok(discover(root, id, false)?.sources)
}

pub(in crate::editor) fn list_for_build(root: &Path, id: &AssetId) -> Result<Vec<PathBuf>> {
    Ok(discover(root, id, true)?.sources)
}

fn discover(root: &Path, id: &AssetId, strict: bool) -> Result<SourceScan> {
    let src = source_directory(root, id)?;
    let mut scan = SourceScan {
        strict,
        remaining: MAX_ENTRIES,
        sources: Vec::new(),
    };
    let result = scan.walk(&src, Path::new(""), 0);
    if strict {
        result?;
    }
    scan.sources.sort_unstable();
    Ok(scan)
}

fn source_directory(root: &Path, id: &AssetId) -> Result<PathBuf> {
    let entry = source_path(root, id)?;
    let src = entry.parent().context("Missing Rust source directory")?;
    // The project path is canonical. Inspect the four crate ancestors below it for reparse points.
    for directory in src.ancestors().take(4) {
        ordinary_metadata(directory)?;
    }
    ordinary_metadata(&entry)?;
    Ok(src.to_owned())
}

fn ordinary_relative_path(path: &Path) -> bool {
    let raw = path.as_os_str().as_encoded_bytes();
    raw.split(|&byte| byte == b'/' || cfg!(windows) && byte == b'\\')
        .all(|part| {
            !part.is_empty()
                && part != b"."
                && part != b".."
                && !part.contains(&0)
                && !(cfg!(windows) && part.contains(&b':'))
        })
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn is_rust_source(path: &Path) -> bool {
    path.extension() == Some(OsStr::new("rs"))
}

fn ordinary_metadata(path: &Path) -> Result<Metadata> {
    let metadata =
        fs::symlink_metadata(path).with_context(|| format!("Inspect {}", path.display()))?;
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & REPARSE_POINT != 0
    };
    #[cfg(not(windows))]
    let linked = metadata.is_symlink();
    ensure!(!linked, "Linked Rust source path: {}", path.display());
    Ok(metadata)
}

fn checked_metadata(path: &Path) -> Result<Metadata> {
    let metadata = ordinary_metadata(path)?;
    let resolved = path
        .canonicalize()
        .with_context(|| format!("Locate {}", path.display()))?;
    ensure!(
        resolved.as_os_str() == path.as_os_str(),
        "Rust source resolves to a different path: {}",
        path.display()
    );
    Ok(metadata)
}

struct SourceScan {
    strict: bool,
    remaining: usize,
    sources: Vec<PathBuf>,
}

impl SourceScan {
    fn walk(&mut self, directory: &Path, relative: &Path, depth: usize) -> Result<()> {
        let entries = fs::read_dir(directory)
            .with_context(|| format!("List Rust source directory {}", directory.display()))?;
        for entry in entries {
            if !self.strict && (self.remaining == 0 || self.sources.len() == MAX_SOURCES) {
                break;
            }
            ensure!(
                self.remaining > 0,
                "Rust source tree exceeds {MAX_ENTRIES} entries"
            );
            self.remaining -= 1;
            let result = self.inspect(directory, relative, depth, entry);
            if self.strict {
                result?;
            }
        }
        Ok(())
    }

    fn inspect(
        &mut self,
        directory: &Path,
        relative: &Path,
        depth: usize,
        entry: io::Result<DirEntry>,
    ) -> Result<()> {
        let entry =
            entry.with_context(|| format!("Read Rust source directory {}", directory.display()))?;
        let absolute = entry.path();
        let kind = entry
            .file_type()
            .with_context(|| format!("Inspect {}", absolute.display()))?;
        // On Unix, determining whether a symlink points to a directory would follow it.
        ensure!(
            !kind.is_symlink(),
            "Linked Rust source path: {}",
            absolute.display()
        );
        let name = entry.file_name();
        let name = Path::new(&name);
        if self.strict && cfg!(windows) && !kind.is_dir() && !is_rust_source(name) {
            ensure!(
                !name
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("rs")),
                "Rust source must use a lowercase .rs extension: {}",
                absolute.display()
            );
        }
        let file = !kind.is_dir() && is_rust_source(name);
        if !file && !kind.is_dir() {
            return Ok(());
        }
        ensure!(
            ordinary_relative_path(name),
            "Invalid Rust source path: {}",
            absolute.display()
        );
        let child = relative.join(name);
        if child == Path::new("lib.rs") {
            return Ok(());
        }
        let metadata = checked_metadata(&absolute)?;
        if file {
            ensure!(
                metadata.is_file(),
                "Not a regular Rust source file: {}",
                absolute.display()
            );
            ensure!(
                self.sources.len() < MAX_SOURCES,
                "Rust source tree exceeds {MAX_SOURCES} sibling files"
            );
            self.sources.push(child);
            Ok(())
        } else {
            ensure!(
                metadata.is_dir(),
                "Not a Rust source directory: {}",
                absolute.display()
            );
            ensure!(
                depth < MAX_NESTED_DIRECTORIES,
                "Rust source tree exceeds {MAX_NESTED_DIRECTORIES} nested directories"
            );
            self.walk(&absolute, &child, depth + 1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_sources_list_and_validate_regular_siblings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let src = root.join("source/rust/demo/src");
        let id = AssetId::parse("plugin/demo")?;
        fs::create_dir_all(src.join("mechanics"))?;
        fs::create_dir(src.join("folder.rs"))?;
        for name in [
            "lib.rs",
            "z.rs",
            "mechanics/lib.rs",
            "mechanics/motion.rs",
            "upper.RS",
            "notes.txt",
        ] {
            fs::write(src.join(name), b"")?;
        }
        fs::write(src.with_file_name("outside.rs"), b"")?;
        let mut nested = src.clone();
        for _ in 0..=MAX_NESTED_DIRECTORIES {
            nested.push("d");
            fs::create_dir(&nested)?;
        }
        fs::write(nested.join("deep.rs"), b"")?;

        let expected = ["mechanics/lib.rs", "mechanics/motion.rs", "z.rs"].map(PathBuf::from);
        assert_eq!(list(&root, &id)?, expected);
        for relative in expected.into_iter().chain([PathBuf::from("lib.rs")]) {
            assert_eq!(path(&root, &id, &relative)?, src.join(relative));
        }
        for invalid in [
            "../outside.rs",
            "mechanics/./motion.rs",
            "mechanics/../z.rs",
            "./z.rs",
            "z.rs/",
            "folder.rs",
            "missing.rs",
            "upper.RS",
            "upper.rs",
            "notes.txt",
        ] {
            assert!(path(&root, &id, Path::new(invalid)).is_err(), "{invalid}");
        }
        assert!(path(&root, &id, &src.join("z.rs")).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rust_sources_skip_linked_files_and_directories() -> Result<()> {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let src = root.join("source/rust/demo/src");
        let id = AssetId::parse("plugin/demo")?;
        fs::create_dir_all(&src)?;
        fs::write(src.join("lib.rs"), b"")?;
        fs::write(src.join("valid.rs"), b"")?;
        symlink(src.join("valid.rs"), src.join("linked.rs"))?;
        symlink(&src, src.join("linked"))?;

        assert_eq!(list(root, &id)?, [PathBuf::from("valid.rs")]);
        assert!(
            list_for_build(root, &id)
                .unwrap_err()
                .to_string()
                .contains("Linked Rust source path")
        );
        assert!(path(root, &id, Path::new("linked.rs")).is_err());
        assert!(path(root, &id, Path::new("linked/valid.rs")).is_err());
        Ok(())
    }

    #[test]
    fn rust_sources_build_rejects_discovery_truncation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let src = root.join("source/rust/demo/src");
        let id = AssetId::parse("plugin/demo")?;
        fs::create_dir_all(&src)?;
        fs::write(src.join("lib.rs"), b"")?;
        for file in 0..MAX_SOURCES {
            fs::write(src.join(format!("module_{file}.rs")), b"")?;
        }
        fs::write(src.join("notes.txt"), b"")?;
        assert_eq!(list_for_build(root, &id)?.len(), MAX_SOURCES);
        fs::write(src.join("overflow.rs"), b"")?;
        assert_eq!(list(root, &id)?.len(), MAX_SOURCES);
        assert!(
            list_for_build(root, &id)
                .unwrap_err()
                .to_string()
                .contains("sibling files")
        );
        Ok(())
    }
}
