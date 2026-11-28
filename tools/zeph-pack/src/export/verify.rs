use std::{
    fs::File,
    io::{self, Read, Seek},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};

mod integrity;

const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const DIAGNOSTIC_LIMIT: u64 = 8 * 1024;
const STDERR_LIMIT: u64 = 64 * 1024;

pub(super) fn package(
    root: &Path,
    executable: &Path,
    mut on_poll: impl FnMut() -> Result<()>,
) -> Result<()> {
    let before = integrity::scan(root, None, &mut on_poll)?;
    player(executable, "--check-project", &mut on_poll)?;
    integrity::scan(root, Some(before), &mut on_poll)?;
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn exchange(stage: &Path, output: &Path, scratch: &Path) -> io::Result<()> {
    zeph_fs::exchange_directories(stage, output, scratch)
}

#[cfg(windows)]
pub(super) fn exchange(stage: &Path, output: &Path, scratch: &Path) -> io::Result<()> {
    retry_exchange(output, || {
        zeph_fs::exchange_directories(stage, output, scratch)
    })
}

#[cfg(windows)]
fn retry_exchange(output: &Path, mut operation: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_millis(400);
    loop {
        match operation() {
            // A just-checked executable can briefly keep its staging directory open.
            Err(error)
                if matches!(error.raw_os_error(), Some(5 | 32 | 33))
                    && Instant::now() < deadline
                    && output.try_exists().is_ok_and(|exists| exists) =>
            {
                thread::sleep(POLL_INTERVAL);
            }
            result => return result,
        }
    }
}

pub(super) fn streamline_abi(executable: &Path) -> Result<()> {
    let executable = executable
        .canonicalize()
        .context("Locate the player for the NVIDIA ABI check")?;
    let command = format!("--check-streamline-abi={}", zeph_streamline::BRIDGE_ABI);
    player(&executable, &command, || Ok(()))
        .context("Use the player from the same Zeph3D tool build as the NVIDIA bridge")
}

fn player(
    executable: &Path,
    argument: &str,
    mut on_poll: impl FnMut() -> Result<()>,
) -> Result<()> {
    let work = tempfile::Builder::new()
        .prefix(".zeph-pack-check-")
        .tempdir()
        .context("create independent working directory for player check")?;
    let mut stderr =
        tempfile::tempfile_in(work.path()).context("capture player check diagnostics")?;
    let mut command = Command::new(executable);
    command
        .arg(argument)
        .current_dir(work.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr.try_clone()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    on_poll()?;
    let mut child = Running(command.spawn().context("start staged player check")?);
    let started = Instant::now();
    loop {
        if let Some(status) = child.0.try_wait().context("poll staged player check")? {
            if status.success() {
                return Ok(());
            }
            bail!(
                "staged player check failed ({status}){}",
                diagnostics(&mut stderr)?
            );
        }
        on_poll()?;
        if started.elapsed() >= CHECK_TIMEOUT {
            bail!(
                "staged player check timed out after {} seconds",
                CHECK_TIMEOUT.as_secs()
            );
        }
        if stderr.metadata()?.len() > STDERR_LIMIT {
            bail!("staged player check exceeded the diagnostic output limit");
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn diagnostics(stderr: &mut File) -> Result<String> {
    stderr.rewind().context("rewind player check diagnostics")?;
    let mut bytes = Vec::new();
    stderr
        .take(DIAGNOSTIC_LIMIT)
        .read_to_end(&mut bytes)
        .context("read player check diagnostics")?;
    let text = String::from_utf8_lossy(&bytes);
    let suffix = if stderr.metadata()?.len() > DIAGNOSTIC_LIMIT {
        "\n[diagnostics truncated]"
    } else {
        ""
    };
    Ok(if text.trim().is_empty() && suffix.is_empty() {
        String::new()
    } else {
        format!("\n{}{suffix}", text.trim())
    })
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::{fs, os::windows::fs::OpenOptionsExt};

    use super::*;

    #[test]
    fn directory_install_waits_for_a_directory_handle_to_close() -> Result<()> {
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        let root = tempfile::tempdir()?;
        let stage = root.path().join("stage");
        let output = root.path().join("output");
        fs::create_dir(&stage)?;
        fs::write(stage.join("marker"), "verified")?;
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&stage)?;
        assert!(zeph_fs::rename_no_replace(&stage, &output).is_err());
        thread::scope(|scope| {
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(60));
                drop(handle);
            });
            zeph_fs::install_directory(&stage, &output)
        })?;
        assert_eq!(fs::read_to_string(output.join("marker"))?, "verified");
        assert!(!stage.exists());
        fs::create_dir(&stage)?;
        assert!(zeph_fs::install_directory(&stage, &output).is_err());
        assert!(stage.exists());
        assert_eq!(fs::read_to_string(output.join("marker"))?, "verified");
        Ok(())
    }
}
