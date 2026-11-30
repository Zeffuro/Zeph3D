use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, RuntimeAssetDir};

use super::{
    AssetBrowser, import::prepare_parent, jobs::project_root, runtime_move::lock_runtime_locations,
    watch::Changes,
};

#[derive(PartialEq)]
pub(in crate::editor) struct PluginDestination {
    path: PathBuf,
    previous: Option<Vec<u8>>,
}

impl PluginDestination {
    fn inspect(root: &Path, id: &AssetId) -> Result<Self> {
        let directory = RuntimeAssetDir::open(&root.join("assets"))?;
        let relative = directory.relative_path(id)?;
        directory.validate_destination(id, &relative)?;
        let previous = match directory.require(id) {
            Ok(_) => Some(directory.load_wasm_plugin(id)?),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == ErrorKind::NotFound) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        Ok(Self {
            path: Path::new("assets").join(relative.as_ref()),
            previous,
        })
    }

    pub(in crate::editor) fn exists(&self) -> bool {
        self.previous.is_some()
    }

    pub(in crate::editor) fn matches(&self, candidate: &[u8]) -> bool {
        self.previous.as_deref() == Some(candidate)
    }
}

impl AssetBrowser {
    pub(in crate::editor) fn rust_plugin_destination(
        &self,
        id: &AssetId,
    ) -> Result<PluginDestination> {
        PluginDestination::inspect(&project_root(&self.root)?, id)
    }

    pub(in crate::editor) fn install_rust_plugin(
        &mut self,
        id: &AssetId,
        destination: PluginDestination,
        candidate: &[u8],
    ) -> Result<()> {
        let root = project_root(&self.root)?;
        prepare_parent(&root, &destination.path, true)?;
        let _lock = lock_runtime_locations(&root.join("assets"))?;
        ensure!(
            PluginDestination::inspect(&root, id)? == destination,
            "{id} changed during the build. Build again to use the current asset location."
        );
        if destination.previous.as_deref() == Some(candidate) {
            return Ok(());
        }
        let output = root.join(&destination.path);
        let mut stage = tempfile::NamedTempFile::new_in(output.parent().context("Plugin parent")?)?;
        stage.write_all(candidate)?;
        if destination.exists() {
            stage
                .as_file()
                .set_permissions(fs::metadata(&output)?.permissions())?;
        }
        stage.as_file().sync_all()?;
        if destination.exists() {
            stage.persist(&output)
        } else {
            stage.persist_noclobber(&output)
        }
        .with_context(|| format!("Publish {id}"))?;

        if let Some(signal) = &self.signal {
            signal.queue(Changes::source(&destination.path));
        } else if let Err(error) = self.refresh() {
            self.watch_warning = Some(format!("Compiled script saved. Refresh assets: {error:#}"));
        }
        Ok(())
    }
}
