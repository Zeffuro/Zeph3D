use std::{
    cell::OnceCell,
    collections::{HashMap, hash_map::Entry},
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};

use crate::{
    Asset, AssetId, Dependency, DependencyKind, EnvironmentMap, FontAsset, Mesh, SkinAsset,
    Texture, embedded_texture_id, read_file,
};

const MAX_VISITED: usize = 250_000;
const MAX_DEPTH: usize = 32;
const MAX_INDEX_BYTES: usize = 64 * 1024 * 1024;

pub struct CookedAssetDir {
    root: PathBuf,
    relocated: OnceCell<HashMap<AssetId, Candidate>>,
}

enum Candidate {
    Unique(PathBuf),
    Ambiguous,
}

impl CookedAssetDir {
    pub fn open(directory: &Path) -> Result<Self> {
        let root = if directory.is_absolute() {
            directory.to_owned()
        } else {
            std::env::current_dir()?.join(directory)
        };
        let name = root
            .file_name()
            .context("missing cooked asset directory name")?;
        let parent = root
            .parent()
            .context("missing cooked asset directory parent")?;
        let root = parent.canonicalize()?.join(name);
        match root.symlink_metadata() {
            Ok(metadata) => ensure!(
                metadata.is_dir() && same_path(&root.canonicalize()?, &root),
                "{} must be an ordinary cooked asset directory",
                root.display()
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("inspect {}", root.display())),
        }
        Ok(Self {
            root,
            relocated: OnceCell::new(),
        })
    }

    pub fn directory(&self) -> &Path {
        &self.root
    }

    pub fn find(&self, id: &AssetId) -> Result<Option<PathBuf>> {
        let expected = self.root.join(id.relative_path());
        match expected.symlink_metadata() {
            Ok(_) => return checked_file(&expected).map(Some),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("inspect {}", expected.display()));
            }
        }
        match self.relocated_index()?.get(id) {
            Some(Candidate::Unique(path)) => checked_file(path).map(Some),
            Some(Candidate::Ambiguous) => bail!("multiple relocated cooked files declare ID {id}"),
            None => Ok(None),
        }
    }

    pub fn relocated_ids(&self) -> Result<impl Iterator<Item = &AssetId>> {
        Ok(self.relocated_index()?.keys())
    }

    fn relocated_index(&self) -> Result<&HashMap<AssetId, Candidate>> {
        if self.relocated.get().is_none() {
            let _ = self.relocated.set(discover(&self.root)?);
        }
        Ok(self.relocated.get().expect("relocated assets were indexed"))
    }

    pub fn require(&self, id: &AssetId) -> Result<PathBuf> {
        self.find(id)?.with_context(|| {
            format!(
                "cooked asset {id} is missing. Expected {} or one relocated file under {}",
                self.root.join(id.relative_path()).display(),
                self.root.display(),
            )
        })
    }

    pub fn kind(&self, id: &AssetId) -> Result<crate::AssetKind> {
        let path = self.require(id)?;
        let file = File::open(&path).with_context(|| format!("open {}", path.display()))?;
        let bytes = file.metadata()?.len();
        let (actual, kind) = Asset::read_identity(file, bytes)
            .with_context(|| format!("read asset header {}", path.display()))?;
        ensure!(&actual == id, "asset {id} declares a different ID {actual}");
        Ok(kind)
    }

    pub fn load_mesh(&self, id: &AssetId) -> Result<Mesh> {
        self.load(id, Mesh::decode)
    }

    pub fn load_texture(&self, id: &AssetId) -> Result<Texture> {
        self.load(id, Texture::decode)
    }

    pub fn load_font(&self, id: &AssetId) -> Result<FontAsset> {
        self.load(id, FontAsset::decode)
    }

    pub fn load_shared_texture(&self, dependency: &Dependency) -> Result<Texture> {
        self.load(&dependency.id, |asset| shared_texture(asset, dependency))
    }

    pub fn install_shared_texture(&self, dependency: &Dependency, bytes: &[u8]) -> Result<()> {
        shared_texture(&Asset::decode(bytes)?, dependency)?;
        if self.find(&dependency.id)?.is_some() {
            self.load_shared_texture(dependency)?;
            return Ok(());
        }
        let relative = dependency.id.relative_path();
        let mut parent = self.root.clone();
        create_directory(&parent)?;
        for component in relative
            .parent()
            .context("shared texture has no directory")?
            .components()
        {
            parent.push(component);
            create_directory(&parent)?;
        }
        let output = self.root.join(relative);
        let mut file = tempfile::NamedTempFile::new_in(&parent)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(&output) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
                self.load_shared_texture(dependency)?;
                Ok(())
            }
            Err(error) => Err(error).with_context(|| format!("install {}", output.display())),
        }
    }

    pub fn load_skin(&self, id: &AssetId) -> Result<SkinAsset> {
        self.load(id, SkinAsset::decode)
    }

    pub fn load_environment(&self, id: &AssetId) -> Result<EnvironmentMap> {
        self.load(id, EnvironmentMap::decode)
    }

    fn load<T>(&self, id: &AssetId, decode: impl FnOnce(&Asset<'_>) -> Result<T>) -> Result<T> {
        let path = self.require(id)?;
        let bytes = read_file(&path)?;
        let asset = Asset::decode(&bytes).with_context(|| format!("decode {}", path.display()))?;
        ensure!(
            &asset.id == id,
            "asset {} declares ID {} instead of {id}",
            path.display(),
            asset.id
        );
        decode(&asset).with_context(|| format!("read asset {id}"))
    }
}

fn shared_texture(asset: &Asset<'_>, dependency: &Dependency) -> Result<Texture> {
    ensure!(
        asset.id == dependency.id
            && dependency.kind == DependencyKind::Asset
            && asset.hash == dependency.hash,
        "shared texture {} has a stale dependency hash",
        dependency.id
    );
    let texture = Texture::decode(asset)?;
    ensure!(
        embedded_texture_id(texture.ktx2()) == dependency.id,
        "shared texture {} has the wrong content ID",
        dependency.id
    );
    Ok(texture)
}

fn create_directory(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error).with_context(|| format!("create {}", path.display())),
    }
    ensure!(
        path.symlink_metadata()?.is_dir() && same_path(&path.canonicalize()?, path),
        "{} must be an ordinary cooked asset directory",
        path.display()
    );
    Ok(())
}

fn checked_file(path: &Path) -> Result<PathBuf> {
    let resolved = path
        .canonicalize()
        .with_context(|| format!("resolve {}", path.display()))?;
    ensure!(
        path.symlink_metadata()?.is_file() && same_path(&resolved, path),
        "{} must be an ordinary cooked asset file without links",
        path.display()
    );
    Ok(resolved)
}

fn same_path(left: &Path, right: &Path) -> bool {
    left == right
        || cfg!(windows)
            && left
                .to_str()
                .zip(right.to_str())
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

fn discover(root: &Path) -> Result<HashMap<AssetId, Candidate>> {
    let mut found = HashMap::new();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(found),
        Err(error) => return Err(error).with_context(|| format!("scan {}", root.display())),
    };
    let mut stack = vec![entries];
    let mut visited = 0;
    let mut budget = 0;
    while let Some(entries) = stack.last_mut() {
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        let entry = entry?;
        visited += 1;
        ensure!(
            visited <= MAX_VISITED,
            "cooked asset discovery exceeded the {MAX_VISITED}-entry limit"
        );
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() && same_path(&path.canonicalize()?, &path) {
            ensure!(
                stack.len() < MAX_DEPTH,
                "cooked asset discovery exceeded the {MAX_DEPTH}-directory depth limit"
            );
            stack.push(fs::read_dir(&path).with_context(|| format!("scan {}", path.display()))?);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zasset"))
        {
            let file =
                File::open(&path).with_context(|| format!("scan asset {}", path.display()))?;
            let size = file.metadata()?.len();
            let Ok(id) = Asset::read_id(file, size) else {
                continue;
            };
            if path == root.join(id.relative_path()) {
                continue;
            }
            match found.entry(id) {
                Entry::Vacant(slot) => {
                    budget += 128 + slot.key().as_str().len() + path.as_os_str().len();
                    ensure!(
                        budget <= MAX_INDEX_BYTES,
                        "relocated cooked assets exceed the discovery memory limit"
                    );
                    slot.insert(Candidate::Unique(path));
                }
                Entry::Occupied(mut slot) => {
                    slot.insert(Candidate::Ambiguous);
                }
            }
        }
    }
    Ok(found)
}
