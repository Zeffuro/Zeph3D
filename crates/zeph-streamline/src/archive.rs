use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use zip::ZipArchive;

use crate::manifest::{ARCHIVE_BYTES, ARCHIVE_SHA256, ARCHIVE_URL, FileSpec, regular, sha256};

pub(crate) fn download(output: &Path, progress: &mut impl FnMut(u64) -> Result<()>) -> Result<()> {
    let system =
        std::env::var_os("SystemRoot").context("Windows system directory is unavailable")?;
    let system = Path::new(&system);
    ensure!(
        system.is_absolute(),
        "Windows system directory must be absolute"
    );
    let mut command = Command::new(system.join("System32").join("curl.exe"));
    command
        .args([
            "--disable",
            "--location",
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "20",
            "--max-time",
            "900",
            "--max-filesize",
        ])
        .arg(ARCHIVE_BYTES.to_string())
        .arg("--output")
        .arg(output)
        .arg(ARCHIVE_URL)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let mut child = command
        .spawn()
        .context("Start Windows curl. You can also import the official ZIP")?;
    let result = (|| {
        loop {
            let bytes = output.metadata().map_or(0, |meta| meta.len());
            ensure!(
                bytes <= ARCHIVE_BYTES,
                "Download exceeds the pinned SDK size"
            );
            progress(bytes)?;
            if let Some(status) = child.try_wait()? {
                ensure!(
                    status.success(),
                    "NVIDIA download failed ({status}). Retry or import the official ZIP"
                );
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

pub(crate) fn open(path: &Path) -> Result<ZipArchive<File>> {
    open_verified(path, ARCHIVE_BYTES, ARCHIVE_SHA256)
}

fn open_verified(path: &Path, bytes: u64, hash: &str) -> Result<ZipArchive<File>> {
    let mut file = regular(path)?;
    ensure!(
        file.metadata()?.len() == bytes && sha256(&mut file)? == hash,
        "Archive differs from NVIDIA's pinned Streamline 2.14.16 Windows x64 release. Re-download the official x64 ZIP"
    );
    file.seek(SeekFrom::Start(0))?;
    ZipArchive::new(file).context("Open the verified NVIDIA ZIP")
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write};

    use super::*;

    const NOTICE: FileSpec = FileSpec {
        path: "bin/x64/notice.txt",
        name: "notice.txt",
        bytes: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    };

    #[test]
    fn validates_zip_and_only_extracts_reviewed_entry() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let zip_path = scratch.path().join("runtime.zip");
        let mut writer = zip::ZipWriter::new(File::create_new(&zip_path)?);
        writer.start_file(NOTICE.path, zip::write::SimpleFileOptions::default())?;
        writer.write_all(b"abc")?;
        writer.start_file(
            "bin/x64/development/unused.dll",
            zip::write::SimpleFileOptions::default(),
        )?;
        writer.write_all(b"ignored")?;
        writer.finish()?;
        let length = zip_path.metadata()?.len();
        let digest = sha256(&mut regular(&zip_path)?)?;
        assert!(open_verified(&zip_path, length, NOTICE.sha256).is_err());
        let output = scratch.path().join("output");
        fs::create_dir(&output)?;
        let mut archive = open_verified(&zip_path, length, &digest)?;
        assert!(
            extract(
                &mut archive,
                FileSpec {
                    path: "missing",
                    ..NOTICE
                },
                &output
            )
            .is_err()
        );
        extract(&mut archive, NOTICE, &output)?;
        assert_eq!(fs::read(output.join(NOTICE.name))?, b"abc");
        assert_eq!(fs::read_dir(output)?.count(), 1);
        Ok(())
    }

    #[test]
    fn rejects_wrong_entry_digest_even_in_verified_archive() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let zip_path = scratch.path().join("modified.zip");
        let mut writer = zip::ZipWriter::new(File::create_new(&zip_path)?);
        writer.start_file(NOTICE.path, zip::write::SimpleFileOptions::default())?;
        writer.write_all(b"abd")?;
        writer.finish()?;
        let length = zip_path.metadata()?.len();
        let digest = sha256(&mut regular(&zip_path)?)?;
        let mut archive = open_verified(&zip_path, length, &digest)?;
        assert!(extract(&mut archive, NOTICE, scratch.path()).is_err());
        Ok(())
    }
}

pub(crate) fn extract(archive: &mut ZipArchive<File>, spec: FileSpec, stage: &Path) -> Result<()> {
    let entry = archive
        .by_name(spec.path)
        .with_context(|| format!("Archive is missing {}", spec.path))?;
    ensure!(
        entry.is_file() && entry.size() == spec.bytes,
        "Invalid archive entry {}",
        spec.path
    );
    let output = stage.join(spec.name);
    let mut file = File::create_new(&output)?;
    std::io::copy(&mut entry.take(spec.bytes + 1), &mut file)?;
    file.flush()?;
    file.sync_all()?;
    let mut written = regular(&output)?;
    ensure!(
        written.metadata()?.len() == spec.bytes && sha256(&mut written)? == spec.sha256,
        "Archive entry {} failed verification",
        spec.path
    );
    Ok(())
}
