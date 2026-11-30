use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use zeph_editor::extensions::{
    PanelId, Registry,
    package::{MAX_PACKAGES, Package},
};
use zeph_render::components::ComponentSet;

use super::{DESCRIPTORS, Editor};

const DIRECTORY: &str = ".zeph-editor-extensions";
const MAX_DISCOVERY_FILES: usize = MAX_PACKAGES * 4;

pub(super) struct Packages {
    directory: PathBuf,
    installed: BTreeMap<String, Package>,
    inactive: BTreeMap<String, String>,
    runtime_validated: BTreeSet<String>,
    pub(super) problems: Vec<String>,
    pub(super) path: String,
}

impl Packages {
    pub(super) fn load(root: &Path) -> Self {
        let mut packages = Self {
            directory: root.join(DIRECTORY),
            installed: BTreeMap::new(),
            inactive: BTreeMap::new(),
            runtime_validated: BTreeSet::new(),
            problems: Vec::new(),
            path: String::new(),
        };
        if let Err(error) = packages.read_installed() {
            packages.problems.push(format!("{error:#}"));
        }
        packages
    }

    fn check_directory(&self) -> Result<bool> {
        match fs::symlink_metadata(&self.directory) {
            Ok(metadata) => {
                ensure!(
                    metadata.file_type().is_dir(),
                    "Invalid {DIRECTORY} directory"
                );
                Ok(true)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn read_installed(&mut self) -> Result<()> {
        if !self.check_directory()? {
            return Ok(());
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            if entry.path().extension().is_some_and(|ext| ext == "json") {
                if entries.len() == MAX_DISCOVERY_FILES {
                    self.problems
                        .push("Too many files in the extension directory".into());
                    break;
                }
                entries.push(entry);
            }
        }
        entries.sort_unstable_by_key(|entry| entry.file_name());
        for entry in entries {
            let result = (|| {
                ensure!(
                    entry.file_type()?.is_file(),
                    "Expected a regular manifest file"
                );
                let package = Package::read(&entry.path())?;
                ensure!(
                    entry.file_name() == format!("{}.json", package.owner).as_str(),
                    "Manifest filename does not match its owner"
                );
                Self::validate(&package)?;
                ensure!(
                    self.installed.len() < MAX_PACKAGES,
                    "Extension limit reached"
                );
                self.installed.insert(package.owner.clone(), package);
                Ok::<_, anyhow::Error>(())
            })();
            if let Err(error) = result {
                self.problems
                    .push(format!("{}: {error:#}", entry.path().display()));
            }
        }
        Ok(())
    }

    fn validate(package: &Package) -> Result<()> {
        ensure!(
            !DESCRIPTORS
                .iter()
                .any(|descriptor| descriptor.owner == package.owner),
            "Owner {} belongs to a compiled extension",
            package.owner
        );
        package.validate()
    }

    fn install(&mut self, source: &Path, registry: &Registry) -> Result<()> {
        ensure!(
            self.installed.len() < MAX_PACKAGES,
            "Too many installed extensions"
        );
        let package = Package::read(source)?;
        Self::validate(&package)?;
        ensure!(
            !self.installed.contains_key(&package.owner),
            "Extension {} is already installed",
            package.owner
        );
        if let Some(issue) = self.dependency_issue(&package, registry) {
            anyhow::bail!("{issue}");
        }
        package
            .validate_runtime()
            .context("Activate package behavior")?;
        if !self.check_directory()? {
            match fs::create_dir(&self.directory) {
                Ok(()) => (),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    ensure!(self.check_directory()?, "Extension directory disappeared");
                }
                Err(error) => return Err(error.into()),
            }
        }
        let _lock = self.lock()?;
        let mut count = 0;
        for entry in fs::read_dir(&self.directory)? {
            if entry?.path().extension().is_some_and(|ext| ext == "json") {
                count += 1;
                ensure!(
                    count < MAX_PACKAGES,
                    "Too many installed extension manifests"
                );
            }
        }
        let mut stage = tempfile::NamedTempFile::new_in(&self.directory)?;
        serde_json::to_writer(&mut stage, &package)?;
        stage.write_all(b"\n")?;
        stage.as_file().sync_all()?;
        stage
            .persist_noclobber(self.directory.join(format!("{}.json", package.owner)))
            .with_context(|| format!("Install extension {}", package.owner))?;
        self.runtime_validated.insert(package.owner.clone());
        self.installed.insert(package.owner.clone(), package);
        Ok(())
    }

    fn lock(&self) -> Result<File> {
        let path = self.directory.join("install.lock");
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        let lock = match options.clone().create_new(true).open(&path) {
            Ok(lock) => lock,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                ensure!(
                    fs::symlink_metadata(&path)?.file_type().is_file(),
                    "Invalid extension lock"
                );
                options.open(&path)?
            }
            Err(error) => return Err(error.into()),
        };
        lock.try_lock()
            .context("Another extension installation is in progress")?;
        Ok(lock)
    }

    pub(super) fn contains(&self, owner: &str) -> bool {
        self.installed.contains_key(owner)
    }

    pub(super) fn owners(&self) -> impl Iterator<Item = &str> {
        self.installed.keys().map(String::as_str)
    }

    pub(super) fn active(&self) -> impl Iterator<Item = &Package> {
        self.installed
            .values()
            .filter(|package| !self.inactive.contains_key(&package.owner))
    }

    pub(super) fn dock(&self, id: PanelId) -> Option<&Package> {
        self.active().find(|package| package.editor.dock == id)
    }

    pub(super) fn action(&self, id: &str) -> Option<&Package> {
        self.active()
            .find(|package| package.editor.command.as_str() == id)
    }

    pub(super) fn statuses<'a>(
        &'a self,
        requested: &'a BTreeMap<String, bool>,
    ) -> impl Iterator<Item = (&'a Package, bool, Option<&'a str>)> {
        self.installed.values().map(|package| {
            (
                package,
                requested.get(&package.owner).copied().unwrap_or(true),
                self.inactive.get(&package.owner).map(String::as_str),
            )
        })
    }

    pub(super) fn inspect(&self, requested: &BTreeMap<String, bool>) -> Vec<Value> {
        self.statuses(requested)
            .map(|(package, requested, reason)| {
                json!({
                    "owner":package.owner, "version":package.version, "requested":requested,
                    "active":reason.is_none(), "reason":reason, "source":"package",
                })
            })
            .collect()
    }

    fn dependency_issue(&self, package: &Package, registry: &Registry) -> Option<String> {
        for dependency in &package.requires {
            let local = self.installed.get(&dependency.owner);
            let compiled = registry
                .status()
                .iter()
                .find(|status| status.owner == dependency.owner);
            let version = local
                .map(|entry| entry.version)
                .or_else(|| compiled.map(|entry| entry.version));
            match version {
                None => return Some(format!("Missing dependency {}", dependency.owner)),
                Some(version) if version != dependency.version => {
                    return Some(format!(
                        "Dependency {} requires v{}, found v{version}",
                        dependency.owner, dependency.version
                    ));
                }
                Some(_) => (),
            }
            if self.inactive.contains_key(&dependency.owner)
                || compiled.is_some_and(|entry| !entry.active)
            {
                return Some(format!("Dependency {} is inactive", dependency.owner));
            }
        }
        None
    }

    pub(super) fn refresh(&mut self, registry: &Registry, requested: &BTreeMap<String, bool>) {
        self.inactive = self
            .installed
            .keys()
            .map(|owner| (owner.clone(), "Disabled in workspace settings".to_owned()))
            .collect();
        let mut failed = BTreeSet::new();
        loop {
            let ready: Vec<_> = self
                .installed
                .values()
                .filter(|package| {
                    self.inactive.contains_key(&package.owner)
                        && requested.get(&package.owner).copied().unwrap_or(true)
                        && !failed.contains(&package.owner)
                        && self.dependency_issue(package, registry).is_none()
                })
                .map(|package| &package.owner)
                .collect();
            if ready.is_empty() {
                break;
            }
            for owner in ready {
                if !self.runtime_validated.contains(owner) {
                    if let Err(error) = self.installed[owner].validate_runtime() {
                        self.inactive.insert(
                            owner.clone(),
                            format!("Activate package behavior: {error:#}"),
                        );
                        failed.insert(owner.clone());
                        continue;
                    }
                    self.runtime_validated.insert(owner.clone());
                }
                self.inactive.remove(owner);
            }
        }
        for package in self.installed.values() {
            if self.inactive.contains_key(&package.owner)
                && requested.get(&package.owner).copied().unwrap_or(true)
                && !failed.contains(&package.owner)
                && let Some(issue) = self.dependency_issue(package, registry)
            {
                self.inactive.insert(package.owner.clone(), issue);
            }
        }
    }

    pub(super) fn can_enable(&mut self, owner: &str, registry: &Registry) -> Result<()> {
        let package = self
            .installed
            .get(owner)
            .context("Unknown extension package")?;
        if let Some(issue) = self.dependency_issue(package, registry) {
            anyhow::bail!("{issue}");
        }
        if !self.runtime_validated.contains(owner) {
            package
                .validate_runtime()
                .context("Activate package behavior")?;
            self.runtime_validated.insert(owner.to_owned());
        }
        Ok(())
    }
}

impl Editor {
    pub(in crate::editor) fn install_extension_package(&mut self, path: &Path) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish the current edit first"
        );
        let package_path = if path.is_absolute() {
            path.to_owned()
        } else {
            self.extensions
                .packages
                .directory
                .parent()
                .context("Workspace directory")?
                .join(path)
        };
        self.extensions
            .packages
            .install(&package_path, &self.extensions.registry)?;
        self.extensions.refresh_packages();
        Ok(())
    }

    pub(super) fn package_components(package: &Package) -> Result<ComponentSet> {
        let Some(id) = package.runtime_asset()? else {
            return Ok(ComponentSet::default());
        };
        Ok(serde_json::from_value(json!([{
            "type": zeph_render::components::WASM_SCRIPT_ID,
            "version": 1,
            "fields": {"source": id},
        }]))?)
    }

    pub(super) fn publish_package_behavior(&mut self, package: &Package) -> Result<()> {
        let Some(runtime) = &package.runtime else {
            return Ok(());
        };
        #[cfg(feature = "wasm")]
        {
            let id = package
                .runtime_asset()?
                .context("Missing package behavior ID")?;
            let destination = self.assets.rust_plugin_destination(&id)?;
            ensure!(
                !destination.exists() || destination.matches(&runtime.wasm),
                "Runtime asset {id} already contains a different behavior"
            );
            self.assets
                .install_rust_plugin(&id, destination, &runtime.wasm)
        }
        #[cfg(not(feature = "wasm"))]
        {
            let _ = runtime;
            anyhow::bail!("This editor build does not support Wasm actor behavior")
        }
    }
}
