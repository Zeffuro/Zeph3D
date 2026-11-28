use std::{
    ffi::OsString,
    fs,
    io::{ErrorKind, Read},
    path::{Component, Path},
    sync::atomic::AtomicBool,
};

use anyhow::{Context, Result, bail, ensure};

mod assets;
mod changes;
mod process;
pub(super) use assets::AssetVersion;
pub(super) use changes::{change_stage, create_commit, stage_all, unstage_all};
pub(super) use process::command;
use process::{Git, Output};

const METADATA_CAP: usize = 2 * 1024 * 1024;
const PATCH_CAP: usize = 64 * 1024;
const COMMIT_BODY_CAP: usize = 16 * 1024;
pub(super) const HISTORY_LIMIT: usize = 100;
const DIFF_ARGS: [&str; 7] = [
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-relative",
    "--ignore-submodules=dirty",
    "--find-renames",
    "--submodule=short",
];

pub(super) struct Snapshot {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub files: Vec<ChangedFile>,
    pub history: Vec<Commit>,
    pub filters_disabled: bool,
    pub review: Option<Review>,
    pub operation: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Review {
    branch: String,
    head: Option<String>,
    staged: Vec<u8>,
}

pub(super) struct Commit {
    pub id: String,
    pub short_id: String,
    pub date: String,
    pub author: String,
    pub subject: String,
}

pub(super) struct CommitDetails {
    pub body: String,
    pub body_truncated: bool,
    pub files: Vec<ChangedFile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ChangedFile {
    status: String,
    conflicted: bool,
    pub path: Vec<u8>,
    pub previous_path: Option<Vec<u8>>,
}

impl ChangedFile {
    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn staged(&self) -> bool {
        !self.conflicted && self.status != "??" && !self.status.starts_with('.')
    }

    pub fn unstaged(&self) -> bool {
        !self.conflicted && !self.status.ends_with('.')
    }

    pub fn conflicted(&self) -> bool {
        self.conflicted
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PatchKind {
    Commit,
    Staged,
    Unstaged,
    Untracked,
}

pub(super) struct Patch {
    pub kind: PatchKind,
    pub text: String,
    pub truncated: bool,
    pub asset: Option<assets::AssetChange>,
}

impl PatchKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Commit => "Commit",
            Self::Staged => "Staged",
            Self::Unstaged => "Unstaged",
            Self::Untracked => "Untracked",
        }
    }
}

pub(super) fn repository_label(root: &Path) -> Option<String> {
    let git_dir = process::project_git_dir(&root.canonicalize().ok()?).ok()?;
    let head_path = git_dir.join("HEAD");
    if !head_path.metadata().ok()?.is_file() {
        return None;
    }
    let mut head = String::new();
    fs::File::open(head_path)
        .ok()?
        .take(4097)
        .read_to_string(&mut head)
        .ok()?;
    if head.len() > 4096 {
        return None;
    }
    let head = head.trim();
    if let Some(branch) = head
        .strip_prefix("ref: refs/heads/")
        .filter(|name| !name.is_empty())
    {
        return Some(format!("Git ({branch})"));
    }
    let detached = matches!(head.len(), 40 | 64) && head.bytes().all(|c| c.is_ascii_hexdigit());
    detached.then(|| "Git (detached HEAD)".to_owned())
}

pub(super) fn snapshot(root: &Path, cancel: &AtomicBool) -> Result<Option<Snapshot>> {
    match fs::symlink_metadata(root.join(".git")) {
        Ok(_) => (),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("Inspect the project’s .git marker"),
    }
    let mut git = Git::open(root, cancel)?;
    let filters_disabled = git.disable_filters()?;
    let staged_before = changes::staged_entries(&git, None)?;
    let status = git.read(
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--no-ahead-behind",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
            "--renames",
            "-z",
        ],
        METADATA_CAP,
        &[0],
    )?;
    let (branch, head, files) = parse_status(metadata(&status)?)?;
    let branch_ref = changes::branch_ref(&git)?;
    let staged = changes::staged_entries(&git, None)?;
    let unchanged = changes::head(&git)? == head
        && branch_ref
            .as_ref()
            .is_none_or(|name| display(&name.as_bytes()["refs/heads/".len()..]) == branch)
        && !files.iter().any(|file| file.conflicted);
    let branch = branch_ref.as_ref().map(|_| branch);
    let review = branch_ref
        .filter(|_| unchanged && staged == staged_before && !staged.is_empty())
        .map(|branch| Review {
            branch,
            head: head.clone(),
            staged,
        });
    let history = if let Some(head) = &head {
        let output = git.read(
            &[
                "log",
                &format!("--max-count={HISTORY_LIMIT}"),
                "--format=%H%x00%h%x00%as%x00%an%x00%s",
                "--encoding=UTF-8",
                "--no-notes",
                "--no-show-signature",
                "--no-color",
                "-z",
                head,
                "--",
            ],
            METADATA_CAP,
            &[0],
        )?;
        parse_history(metadata(&output)?)?
    } else {
        Vec::new()
    };
    Ok(Some(Snapshot {
        branch,
        head,
        files,
        history,
        filters_disabled,
        review,
        operation: changes::operation_in_progress(&git)?,
    }))
}

pub(super) fn commit_details(root: &Path, id: &str, cancel: &AtomicBool) -> Result<CommitDetails> {
    ensure!(is_id(id), "Invalid Git commit ID");
    let git = Git::open(root, cancel)?;
    let body = git.read(
        &[
            "log",
            "--max-count=1",
            "--format=%b",
            "--encoding=UTF-8",
            "--no-notes",
            "--no-show-signature",
            "--no-color",
            id,
            "--",
        ],
        COMMIT_BODY_CAP,
        &[0],
    )?;
    Ok(CommitDetails {
        body: display_text(&body.bytes, true).trim_end().to_owned(),
        body_truncated: body.truncated,
        files: read_commit_files(&git, id)?,
    })
}

fn read_commit_files(git: &Git<'_>, id: &str) -> Result<Vec<ChangedFile>> {
    let output = git.run(
        commit_query(git, id)?.args(["--name-status", "-z", id, "--"]),
        METADATA_CAP,
        &[0],
    )?;
    let mut records = records(metadata(&output)?);
    let mut files = Vec::new();
    while let Some(status) = records.next() {
        let mut path = next_path(&mut records)?;
        let previous_path = if status.starts_with(b"R") || status.starts_with(b"C") {
            Some(std::mem::replace(&mut path, next_path(&mut records)?))
        } else {
            None
        };
        files.push(ChangedFile {
            status: display(status),
            conflicted: false,
            path,
            previous_path,
        });
    }
    Ok(files)
}

pub(super) fn diff(
    root: &Path,
    commit: Option<&str>,
    file: &ChangedFile,
    cancel: &AtomicBool,
) -> Result<Vec<Patch>> {
    let mut git = Git::open(root, cancel)?;
    let path = git_path(&file.path)?;
    let previous_path = file.previous_path.as_deref().map(git_path).transpose()?;
    let paths = std::iter::once(&path).chain(previous_path.as_ref());
    if let Some(id) = commit {
        let output = git.run(
            commit_query(&git, id)?.args(["-p", id, "--"]).args(paths),
            PATCH_CAP,
            &[0],
        )?;
        return Ok(vec![patch(
            &git,
            root,
            commit,
            file,
            PatchKind::Commit,
            output,
        )]);
    }

    git.disable_filters()?;
    if file.status == "??" {
        let candidate = root.join(&path);
        let resolved = fs::canonicalize(&candidate).context("Resolve the untracked file")?;
        ensure!(
            resolved.starts_with(root) && fs::symlink_metadata(&candidate)?.is_file(),
            "Preview requires a regular file inside the project"
        );
        let output = git.run(
            git.query()
                .args([
                    "diff",
                    "--no-index",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--",
                    "/dev/null",
                ])
                .arg(&path),
            PATCH_CAP,
            &[0, 1],
        )?;
        return Ok(vec![patch(
            &git,
            root,
            commit,
            file,
            PatchKind::Untracked,
            output,
        )]);
    }

    let mut patches = Vec::new();
    for (column, kind) in file
        .status
        .bytes()
        .zip([PatchKind::Staged, PatchKind::Unstaged])
    {
        if column == b'.' {
            continue;
        }
        let mut command = git.query();
        command.arg("diff").args(DIFF_ARGS);
        if kind == PatchKind::Staged {
            command.arg("--cached");
        }
        let output = git.run(command.arg("--").args(paths.clone()), PATCH_CAP, &[0])?;
        patches.push(patch(&git, root, commit, file, kind, output));
    }
    Ok(patches)
}

fn commit_query(git: &Git<'_>, id: &str) -> Result<std::process::Command> {
    ensure!(is_id(id), "Invalid Git commit ID");
    let mut command = git.query();
    command
        .args([
            "diff-tree",
            "--root",
            "-m",
            "--first-parent",
            "-r",
            "--no-commit-id",
        ])
        .args(DIFF_ARGS);
    Ok(command)
}

fn patch(
    git: &Git<'_>,
    root: &Path,
    commit: Option<&str>,
    file: &ChangedFile,
    kind: PatchKind,
    output: Output,
) -> Patch {
    Patch {
        kind,
        text: String::from_utf8_lossy(&output.bytes).into_owned(),
        truncated: output.truncated,
        asset: assets::compare(git, root, commit, file, kind),
    }
}

fn metadata(output: &Output) -> Result<&[u8]> {
    ensure!(!output.truncated, "Git listing exceeds the 2 MiB limit");
    Ok(&output.bytes)
}

fn parse_status(bytes: &[u8]) -> Result<(String, Option<String>, Vec<ChangedFile>)> {
    let mut branch = None;
    let mut head = None;
    let mut files = Vec::new();
    let mut records = records(bytes);
    while let Some(record) = records.next() {
        match record.first() {
            Some(b'#') => {
                if let Some(name) = record.strip_prefix(b"# branch.head ") {
                    branch = Some(display(name));
                } else if let Some(value) = record.strip_prefix(b"# branch.oid ")
                    && value != b"(initial)"
                {
                    let id = std::str::from_utf8(value)?;
                    ensure!(is_id(id), "Invalid Git HEAD");
                    head = Some(id.to_owned());
                }
            }
            Some(b'?') => files.push(ChangedFile {
                status: "??".into(),
                conflicted: false,
                path: record
                    .strip_prefix(b"? ")
                    .context("Invalid Git status record")?
                    .to_vec(),
                previous_path: None,
            }),
            Some(kind @ (b'1' | b'2' | b'u')) => {
                let columns = match kind {
                    b'1' => 9,
                    b'2' => 10,
                    _ => 11,
                };
                let mut fields = record.splitn(columns, |&byte| byte == b' ');
                let status = fields.nth(1).context("Missing Git status flags")?;
                ensure!(status.len() == 2, "Invalid Git status flags");
                let path = fields
                    .nth(columns - 3)
                    .context("Missing Git status path")?
                    .to_vec();
                let previous_path = (*kind == b'2')
                    .then(|| next_path(&mut records))
                    .transpose()?;
                files.push(ChangedFile {
                    status: display(status),
                    conflicted: *kind == b'u',
                    path,
                    previous_path,
                });
            }
            _ => bail!("Unrecognized Git status record"),
        }
    }
    Ok((branch.context("Missing Git branch")?, head, files))
}

fn parse_history(bytes: &[u8]) -> Result<Vec<Commit>> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let fields = bytes
        .strip_suffix(b"\0")
        .context("Incomplete Git history")?
        .split(|&byte| byte == 0);
    let mut history = Vec::new();
    let mut fields = fields.map(display);
    while let Some(id) = fields.next() {
        ensure!(is_id(&id), "Invalid Git commit ID");
        let [Some(short_id), Some(date), Some(author), Some(subject)] =
            std::array::from_fn(|_| fields.next())
        else {
            bail!("Incomplete Git commit record");
        };
        history.push(Commit {
            id,
            short_id,
            date,
            author,
            subject,
        });
    }
    Ok(history)
}

fn records(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes
        .split(|&byte| byte == 0)
        .filter(|record| !record.is_empty())
}

fn next_path<'a>(records: &mut impl Iterator<Item = &'a [u8]>) -> Result<Vec<u8>> {
    Ok(records.next().context("Missing Git path")?.to_vec())
}

fn is_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn git_path(bytes: &[u8]) -> Result<OsString> {
    let path = path_from_bytes(bytes)?;
    ensure!(
        !path.is_empty()
            && Path::new(&path)
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "Git path is outside the project"
    );
    Ok(path)
}

fn path_from_bytes(bytes: &[u8]) -> Result<OsString> {
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(bytes.to_vec())
    };
    #[cfg(not(unix))]
    let path = OsString::from(std::str::from_utf8(bytes).context("Unsupported Git path encoding")?);
    Ok(path)
}

pub(super) fn display(bytes: &[u8]) -> String {
    display_text(bytes, false)
}

fn display_text(bytes: &[u8], multiline: bool) -> String {
    let escape = |ch: char| ch.is_control() && !(multiline && matches!(ch, '\n' | '\t'));
    let text = String::from_utf8_lossy(bytes);
    if !text.chars().any(escape) {
        return text.into_owned();
    }
    let mut display = String::with_capacity(text.len());
    for ch in text.chars() {
        if escape(ch) {
            display.extend(ch.escape_default());
        } else {
            display.push(ch);
        }
    }
    display
}

#[cfg(test)]
mod tests;
