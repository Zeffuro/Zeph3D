use std::{
    fs::File,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_render::Project;
use zeph_streamline::{Configuration, ExportPolicy, cache_root, verify_cache};

use super::{COPY_CHUNK, Stage};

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
    install_payload(stage, &verified.payload, |directory| {
        verified.verify_staged(directory, config)
    })
}

fn install_payload(
    stage: &mut Stage<'_>,
    payload: &[PathBuf],
    verify: impl FnOnce(&Path) -> Result<()>,
) -> Result<Vec<String>> {
    let temporary = tempfile::Builder::new()
        .prefix(".nvidia-")
        .tempdir_in(stage.root)?;
    let runtime = Path::new("streamline");
    let mut pending = Stage {
        root: temporary.path(),
        fingerprint_only: false,
        progress: stage.progress,
        report: &mut |_| Ok(()),
        buffer: vec![0; COPY_CHUNK],
        content: Vec::with_capacity(payload.len()),
    };
    let mut files = Vec::with_capacity(payload.len());
    for path in payload {
        let name = path.file_name().context("Streamline file has no name")?;
        pending.copy(&runtime.join(name), File::open(path)?)?;
        files.push(name.to_string_lossy().into_owned());
    }
    let directory = temporary.path().join(runtime);
    verify(&directory)?;
    zeph_fs::install_directory(&directory, &stage.root.join(runtime))?;
    stage.progress = pending.progress;
    stage.content.extend(pending.content);
    Ok(files)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::export::{ContentFile, Phase, Progress};

    #[test]
    fn streamline_receipt_records_only_verified_installed_payload() -> Result<()> {
        let input = tempfile::tempdir()?;
        let package = tempfile::tempdir()?;
        let files = [
            input.path().join("runtime.dll"),
            input.path().join("NOTICE.txt"),
        ];
        let bytes = [b"fixture runtime".as_slice(), b"fixture notice".as_slice()];
        for (path, data) in files.iter().zip(bytes) {
            fs::write(path, data)?;
        }
        let mut stage = Stage {
            root: package.path(),
            fingerprint_only: true,
            progress: Progress {
                phase: Phase::Stage,
                completed_files: 0,
                staged_bytes: 0,
            },
            report: &mut |_| Ok(()),
            buffer: vec![0; COPY_CHUNK],
            content: Vec::new(),
        };
        let original_progress = stage.progress;
        let error =
            install_payload(&mut stage, &files, |_| anyhow::bail!("Rejected fixture")).unwrap_err();
        assert_eq!(error.to_string(), "Rejected fixture");
        assert_eq!(stage.progress, original_progress);
        assert!(stage.content.is_empty());
        assert!(fs::read_dir(package.path())?.next().is_none());

        let names = install_payload(&mut stage, &files, |directory| {
            for (file, data) in files.iter().zip(bytes) {
                assert_eq!(fs::read(directory.join(file.file_name().unwrap()))?, data);
            }
            Ok(())
        })?;
        assert_eq!(names, ["runtime.dll", "NOTICE.txt"]);
        assert_eq!(stage.content.len(), names.len());
        assert_eq!(stage.progress.completed_files, 2);
        assert_eq!(
            stage.progress.staged_bytes,
            bytes.iter().map(|data| data.len() as u64).sum::<u64>()
        );
        for ((entry, name), data) in stage.content.iter().zip(names).zip(bytes) {
            assert_eq!(
                fs::read(package.path().join("streamline").join(&name))?,
                data
            );
            assert_eq!(
                entry,
                &ContentFile {
                    path: format!("streamline/{name}"),
                    bytes: data.len() as u64,
                    blake3: blake3::hash(data).to_hex().to_string(),
                }
            );
        }
        Ok(())
    }
}
