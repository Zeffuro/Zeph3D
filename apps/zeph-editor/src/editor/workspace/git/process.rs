use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};

use super::path_from_bytes;

pub(in crate::editor::workspace) fn command(root: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(root);
    for (name, _) in env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(name);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub(super) struct Git<'a> {
    root: &'a Path,
    pub dir: PathBuf,
    cancel: &'a AtomicBool,
    deadline: Instant,
    filters: BTreeSet<String>,
}

pub(super) struct Output {
    pub bytes: Vec<u8>,
    pub truncated: bool,
    pub code: Option<i32>,
}

impl<'a> Git<'a> {
    pub fn open(root: &'a Path, cancel: &'a AtomicBool) -> Result<Self> {
        Ok(Self {
            root,
            dir: project_git_dir(root)?,
            cancel,
            deadline: Instant::now() + Duration::from_secs(8),
            filters: BTreeSet::new(),
        })
    }

    pub fn disable_filters(&mut self) -> Result<bool> {
        // Status and worktree diffs can invoke clean filters while checking a file.
        let output = self.read(
            &[
                "config",
                "--includes",
                "--null",
                "--name-only",
                "--get-regexp",
                "^filter\\..*\\.(clean|process|required)$",
            ],
            32 * 1024,
            &[0, 1],
        )?;
        ensure!(
            !output.truncated && (output.code != Some(1) || output.bytes.is_empty()),
            "Could not inspect configured Git filters"
        );
        let names = std::str::from_utf8(&output.bytes).context("Read Git filter names")?;
        for key in names.split_terminator('\0') {
            let (driver, _) = key.rsplit_once('.').context("Invalid Git filter name")?;
            ensure!(!driver.contains('='), "Unsupported Git filter name");
            self.filters.insert(driver.to_owned());
        }
        ensure!(
            self.filters.len() <= 64 && self.filters.iter().map(String::len).sum::<usize>() <= 8192,
            "Too many Git filters to disable"
        );
        Ok(!self.filters.is_empty())
    }

    pub fn read(&self, args: &[&str], cap: usize, accepted: &[i32]) -> Result<Output> {
        self.run(self.query().args(args), cap, accepted)
    }

    pub fn has_filter(&self, name: &str) -> bool {
        self.filters.contains(&format!("filter.{name}"))
    }

    pub fn query(&self) -> Command {
        let mut command = command(self.root);
        let mut git_dir = std::ffi::OsString::from("--git-dir=");
        git_dir.push(git_path_arg(&self.dir).as_os_str());
        command
            .stdin(Stdio::null())
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .args(["--no-pager", "--literal-pathspecs"])
            .arg(git_dir)
            .args([
                "--work-tree=.",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.untrackedCache=false",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "maintenance.auto=false",
                "-c",
                "gc.auto=0",
                "-c",
                "diff.renameLimit=200",
            ]);
        for driver in &self.filters {
            command.args([
                "-c",
                &format!("{driver}.clean="),
                "-c",
                &format!("{driver}.process="),
                "-c",
                &format!("{driver}.required=false"),
            ]);
        }
        command
    }

    pub fn run(&self, command: &mut Command, cap: usize, accepted: &[i32]) -> Result<Output> {
        self.execute(command, cap, accepted, false)
    }

    pub fn write(&self, command: &mut Command, cap: usize) -> Result<Output> {
        self.execute(command, cap, &[0], true)
    }

    fn execute(
        &self,
        command: &mut Command,
        cap: usize,
        accepted: &[i32],
        writes: bool,
    ) -> Result<Output> {
        self.check_deadline()?;
        ensure!(
            project_git_dir(self.root)? == self.dir,
            "Project Git location changed"
        );
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("Launch Git. Make sure Git is available on PATH.")?;
        let stdout = child.stdout.take().expect("Git stdout is piped");
        let stderr = child.stderr.take().expect("Git stderr is piped");
        let (status, mut bytes, stderr) = thread::scope(|scope| {
            let stdout = scope.spawn(|| capture(stdout, cap));
            let stderr = scope.spawn(|| capture(stderr, 8192));
            let status = loop {
                match child.try_wait().context("Wait for Git") {
                    Ok(Some(status)) => break Ok(status),
                    Ok(None) => (),
                    Err(error) => break Err(error),
                }
                if !writes && let Err(error) = self.check_deadline() {
                    break Err(error);
                }
                thread::sleep(Duration::from_millis(10));
            };
            if status.is_err() {
                let _ = child.kill();
                let _ = child.wait();
            }
            Ok::<_, anyhow::Error>((
                status?,
                stdout.join().expect("Git stdout reader")?,
                stderr.join().expect("Git stderr reader")?,
            ))
        })?;
        let code = status.code();
        ensure!(
            code.is_some_and(|code| accepted.contains(&code)),
            "Git exited with {status}: {}",
            String::from_utf8_lossy(&stderr).trim()
        );
        let truncated = bytes.len() > cap;
        bytes.truncate(cap);
        Ok(Output {
            bytes,
            truncated,
            code,
        })
    }

    fn check_deadline(&self) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "Git request canceled");
        ensure!(Instant::now() < self.deadline, "Git request timed out");
        Ok(())
    }
}

pub(super) fn project_git_dir(root: &Path) -> Result<PathBuf> {
    ensure!(root.canonicalize()? == root, "Project Git root changed");
    let marker = root.join(".git");
    let kind = fs::symlink_metadata(&marker).context("Inspect the project’s .git marker")?;
    ensure!(
        marker.canonicalize()? == marker,
        "Project .git marker is redirected"
    );
    if kind.is_dir() {
        ensure!(
            !marker.join("commondir").try_exists()?,
            "Project .git directory refers to shared Git metadata"
        );
        return Ok(marker);
    }
    ensure!(
        kind.is_file(),
        "Project .git marker requires a directory or worktree file"
    );
    let admin = read_git_path(&marker, b"gitdir: ")?;
    let admin = root
        .join(admin)
        .canonicalize()
        .context("Resolve the project worktree’s Git directory")?;
    let worktrees = admin.parent().context("Missing worktrees directory")?;
    let common = worktrees.parent().context("Missing common Git directory")?;
    ensure!(
        worktrees
            .file_name()
            .is_some_and(|name| name == "worktrees")
            && admin
                .join(read_git_path(&admin.join("commondir"), b"")?)
                .canonicalize()?
                == common
            && admin
                .join(read_git_path(&admin.join("gitdir"), b"")?)
                .canonicalize()?
                == marker,
        "Project .git marker does not identify this linked worktree"
    );
    Ok(admin)
}

fn read_git_path(file: &Path, prefix: &[u8]) -> Result<PathBuf> {
    ensure!(
        file.symlink_metadata()?.is_file(),
        "Invalid project Git link file"
    );
    let mut bytes = Vec::new();
    fs::File::open(file)?.take(32769).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 32768,
        "Project Git link exceeds the supported path length"
    );
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    let path = bytes
        .strip_prefix(prefix)
        .context("Invalid project Git link")?;
    ensure!(
        !path.is_empty() && !path.contains(&0),
        "Invalid project Git link path"
    );
    Ok(PathBuf::from(path_from_bytes(path)?))
}

pub(super) fn git_path_arg(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::{ffi::OsString, path::Prefix};

        // Git for Windows does not open index files through Win32 verbatim paths.
        let mut parts = path.components();
        if let Some(std::path::Component::Prefix(prefix)) = parts.next() {
            let mut prefix = match prefix.kind() {
                Prefix::VerbatimDisk(drive) => OsString::from(format!("{}:\\", char::from(drive))),
                Prefix::VerbatimUNC(server, share) => {
                    let mut prefix = OsString::from(r"\\");
                    prefix.push(server);
                    prefix.push(r"\");
                    prefix.push(share);
                    prefix.push(r"\");
                    prefix
                }
                _ => return path.to_owned(),
            };
            parts.next();
            prefix.push(parts.as_path().as_os_str());
            return PathBuf::from(prefix);
        }
    }
    path.to_owned()
}

fn capture(mut output: impl Read, cap: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    output
        .by_ref()
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)?;
    io::copy(&mut output, &mut io::sink())?;
    Ok(bytes)
}
