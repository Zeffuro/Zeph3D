use std::{
    fs::File,
    io::{self, Read, Seek},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use zeph_render::Project;

use super::MANIFEST;

mod integrity;

const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const DIAGNOSTIC_LIMIT: u64 = 8 * 1024;
const STDERR_LIMIT: u64 = 64 * 1024;
const REPORT_LOG_LIMIT: u64 = 1024 * 1024;

pub(super) fn package(
    root: &Path,
    command: Command,
    mut on_poll: impl FnMut() -> Result<()>,
) -> Result<()> {
    let before = integrity::scan(root, None, &mut on_poll)?;
    let project = Project::read_manifest_from(root, File::open(root.join(MANIFEST))?)
        .context("Read the staged manifest for the player check")?;
    let limit = REPORT_LOG_LIMIT
        + project
            .scenes
            .iter()
            .map(|scene| scene.id.len() as u64 + 64)
            .sum::<u64>();
    let report = player(command, "--check-project", Some(limit), &mut on_poll)?;
    verify_report(
        &report,
        project.scenes.iter().map(|scene| scene.id.as_str()),
    )?;
    integrity::scan(root, Some(before), &mut on_poll)?;
    Ok(())
}

fn verify_report<'a>(output: &[u8], scenes: impl ExactSizeIterator<Item = &'a str>) -> Result<()> {
    let text = String::from_utf8_lossy(output);
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let footer = format!("Checked {} scene(s)", scenes.len());
    ensure!(
        lines.next_back() == Some(footer.as_str()),
        "The staged player did not report completion for {} scenes. Use a Zeph3D player that supports the project check.",
        scenes.len()
    );
    for id in scenes {
        ensure!(
            lines.by_ref().any(|line| {
                line.strip_prefix(id)
                    .and_then(|line| line.strip_prefix(": "))
                    .is_some_and(scene_summary)
            }),
            "The staged player did not report the check for scene {id}."
        );
    }
    Ok(())
}

fn scene_summary(line: &str) -> bool {
    if let Some(vertices) = line.strip_suffix(" vertices") {
        return vertices.parse::<u64>().is_ok();
    }
    line.strip_suffix(" visibility instances")
        .and_then(|instances| instances.split_once('/'))
        .is_some_and(|(visible, total)| {
            matches!((visible.parse::<u64>(), total.parse::<u64>()), (Ok(visible), Ok(total)) if visible <= total)
        })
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
    player(Command::new(executable), &command, None, || Ok(()))
        .map(drop)
        .context("Use the player from the same Zeph3D tool build as the NVIDIA bridge")
}

fn player(
    command: Command,
    argument: &str,
    report_limit: Option<u64>,
    mut on_poll: impl FnMut() -> Result<()>,
) -> Result<Vec<u8>> {
    let work = tempfile::Builder::new()
        .prefix(".zeph-pack-check-")
        .tempdir()
        .context("create independent working directory for player check")?;
    let mut stderr =
        tempfile::tempfile_in(work.path()).context("capture player check diagnostics")?;
    let mut stdout = report_limit
        .map(|limit| {
            tempfile::tempfile_in(work.path())
                .map(|file| (file, limit))
                .context("capture player check report")
        })
        .transpose()?;
    let mut child = {
        // Release the command's cloned capture handles before the temporary directory.
        let mut command = command;
        let report_output = match &stdout {
            Some((file, _)) => Stdio::from(file.try_clone()?),
            None => Stdio::null(),
        };
        command
            .arg(argument)
            .current_dir(work.path())
            .stdin(Stdio::null())
            .stdout(report_output)
            .stderr(stderr.try_clone()?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        on_poll()?;
        Running(command.spawn().context("start staged player check")?)
    };
    let started = Instant::now();
    loop {
        let status = child.0.try_wait().context("poll staged player check")?;
        if let Some((file, limit)) = &stdout {
            ensure!(
                file.metadata()?.len() <= *limit,
                "The staged player exceeded the scene report output limit"
            );
        }
        if let Some(status) = status {
            if status.success() {
                let mut report = Vec::new();
                if let Some((file, limit)) = &mut stdout {
                    file.rewind().context("rewind player check report")?;
                    file.take(*limit).read_to_end(&mut report)?;
                }
                return Ok(report);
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

#[cfg(test)]
#[test]
fn checked_report_covers_each_scene_and_requires_completion() -> Result<()> {
    let ids = ["signal-garden", "lantern-courtyard"];
    verify_report(
        b"script note\r\nsignal-garden: 246 vertices\r\nlantern-courtyard: 18/25 visibility instances\r\nChecked 2 scene(s)\r\n",
        ids.into_iter(),
    )?;
    for incomplete in [
        "",
        "Checked 2 scene(s)\n",
        "signal-garden: 246 vertices\nChecked 2 scene(s)\n",
        "signal-garden: 246 vertices\nlantern-courtyard: 5 vertices\nChecked 1 scene(s)\n",
        "lantern-courtyard: 5 vertices\nsignal-garden: 246 vertices\nChecked 2 scene(s)\n",
    ] {
        assert!(verify_report(incomplete.as_bytes(), ids.into_iter()).is_err());
    }
    Ok(())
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
    use std::{
        ffi::OsString,
        fs,
        os::windows::{ffi::OsStringExt, fs::OpenOptionsExt},
        path::PathBuf,
    };

    use super::*;

    fn check_capture_lifetime(
        script: &str,
        report_limit: Option<u64>,
        cancel: bool,
    ) -> Result<Result<Vec<u8>>> {
        let fixture = tempfile::tempdir()?;
        let launcher = fixture.path().join("check.cmd");
        let marker = fixture.path().join("child-cwd.txt");
        fs::write(
            &launcher,
            format!("@echo off\r\ncd > \"%ZEPH_PACK_TEST_CHECK_CWD%\"\r\n{script}"),
        )?;
        let mut command = Command::new("cmd.exe");
        command
            .args(["/d", "/u", "/c"])
            .env("ZEPH_PACK_TEST_CHECK_CWD", &marker);
        let started = Instant::now();
        let result = player(
            command,
            launcher
                .to_str()
                .context("test launcher path must be Unicode")?,
            report_limit,
            || {
                if cancel {
                    ensure!(
                        started.elapsed() < Duration::from_secs(5),
                        "missing player fixture marker"
                    );
                    if fs::metadata(&marker).is_ok_and(|file| file.len() > 0) {
                        bail!("cancelled by fixture");
                    }
                }
                Ok(())
            },
        );
        let marker = fs::read(&marker)?;
        let (pairs, trailing) = marker.as_chunks::<2>();
        ensure!(trailing.is_empty(), "invalid player fixture marker");
        let wide: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
        let work = PathBuf::from(OsString::from_wide(
            wide.strip_suffix(&[13, 10])
                .context("invalid player fixture marker")?,
        ));
        let survived = work.try_exists()?;
        if survived {
            ensure!(
                work.parent()
                    .context("missing player check parent")?
                    .canonicalize()?
                    == std::env::temp_dir().canonicalize()?
                    && work.file_name().is_some_and(|name| name
                        .to_string_lossy()
                        .starts_with(".zeph-pack-check-")),
                "Unexpected player fixture directory {}",
                work.display()
            );
            fs::remove_dir(&work)?;
        }
        assert!(!survived, "Player check left {}", work.display());
        Ok(result)
    }

    #[test]
    fn player_check_releases_captures_after_success() -> Result<()> {
        let report = check_capture_lifetime(
            "cmd /a /d /c echo checked\r\nexit /b 0\r\n",
            Some(4096),
            false,
        )??;
        assert_eq!(report.trim_ascii(), b"checked");
        Ok(())
    }

    #[test]
    fn player_check_releases_captures_after_failure() -> Result<()> {
        let result = check_capture_lifetime(
            "cmd /a /d /c echo verification denied 1>&2\r\nexit /b 7\r\n",
            None,
            false,
        )?;
        let error = result.unwrap_err().to_string();
        assert!(error.contains("verification denied"), "{error}");
        Ok(())
    }

    #[test]
    fn player_check_releases_captures_after_cancellation() -> Result<()> {
        let result = check_capture_lifetime(":pending\r\ngoto pending\r\n", Some(4096), true)?;
        assert_eq!(result.unwrap_err().to_string(), "cancelled by fixture");
        Ok(())
    }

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
