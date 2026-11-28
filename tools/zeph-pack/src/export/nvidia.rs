use std::{fs, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_render::Project;
use zeph_streamline::{Configuration, ExportPolicy, cache_root, verify_cache};

use super::Stage;

#[derive(Clone, Copy, Default)]
pub struct NvidiaExport<'a> {
    pub policy: ExportPolicy,
    pub cache: Option<&'a Path>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum NvidiaReceipt {
    #[default]
    Omitted,
    Unavailable {
        reason: String,
    },
    Included {
        version: &'static str,
        files: Vec<String>,
    },
}

impl NvidiaReceipt {
    pub(super) fn is_omitted(&self) -> bool {
        *self == Self::Omitted
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Omitted => "NVIDIA runtime omitted".into(),
            Self::Unavailable { reason } => format!("NVIDIA runtime omitted: {reason}"),
            Self::Included { version, files } => {
                format!("Included Streamline {version} ({} files)", files.len())
            }
        }
    }
}

pub(super) fn stage(
    stage: &mut Stage<'_>,
    project: &Project,
    options: NvidiaExport<'_>,
    player: &Path,
) -> Result<NvidiaReceipt> {
    if options.policy == ExportPolicy::Omit {
        return Ok(NvidiaReceipt::Omitted);
    }
    stage.poll()?;
    let result = (|| {
        ensure!(
            cfg!(all(windows, target_arch = "x86_64")),
            "NVIDIA payload exports require Windows x64"
        );
        let config = project
            .nvidia()
            .context("Enable NVIDIA DLSS in Project Settings first")?;
        let cache = options
            .cache
            .map_or_else(cache_root, |path| Ok(path.to_owned()))?;
        copy(stage, &cache, config, player)
    })();
    stage.poll()?;
    match (options.policy, result) {
        (_, Ok(files)) => Ok(NvidiaReceipt::Included {
            version: zeph_streamline::VERSION,
            files,
        }),
        (ExportPolicy::IfAvailable, Err(error)) => Ok(NvidiaReceipt::Unavailable {
            reason: format!("{error:#}"),
        }),
        (_, Err(error)) => {
            Err(error.context("Required NVIDIA runtime is unavailable; fix the setup and retry"))
        }
    }
}

fn copy(
    stage: &mut Stage<'_>,
    cache: &Path,
    config: Configuration,
    player: &Path,
) -> Result<Vec<String>> {
    let verified = verify_cache(cache, config)?;
    super::verify::streamline_abi(player)?;
    let temporary = tempfile::Builder::new()
        .prefix(".nvidia-")
        .tempdir_in(stage.root)?;
    let mut files = Vec::new();
    let mut bytes = 0;
    for path in &verified.payload {
        let name = path.file_name().context("Streamline file has no name")?;
        bytes += fs::copy(path, temporary.path().join(name))?;
        files.push(name.to_string_lossy().into_owned());
    }
    verified.verify_staged(temporary.path(), config)?;
    zeph_fs::install_directory(temporary.path(), &stage.root.join("streamline"))?;
    stage.progress.completed_files += files.len();
    stage.progress.staged_bytes += bytes;
    Ok(files)
}
