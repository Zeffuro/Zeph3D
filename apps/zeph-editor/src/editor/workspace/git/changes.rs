use std::{
    collections::BTreeSet,
    fs,
    io::{self, Seek, Write},
    path::Path,
    sync::atomic::AtomicBool,
};

use anyhow::{Context, Result, ensure};

use super::{
    ChangedFile, METADATA_CAP, Review, git_path, is_id, metadata,
    process::{Git, git_path_arg},
    records,
};

pub(super) fn staged_entries(git: &Git<'_>, index: Option<&Path>) -> Result<Vec<u8>> {
    let mut command = git.query();
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", git_path_arg(index));
    }
    let output = git.run(
        command.args([
            "diff",
            "--cached",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--ignore-submodules=none",
            "-z",
            "--",
        ]),
        METADATA_CAP,
        &[0],
    )?;
    metadata(&output)?;
    Ok(output.bytes)
}

pub(super) fn branch_ref(git: &Git<'_>) -> Result<Option<String>> {
    let output = git.read(
        &["symbolic-ref", "--quiet", "--no-recurse", "HEAD"],
        4096,
        &[0, 1],
    )?;
    if output.code == Some(1) {
        return Ok(None);
    }
    ensure!(!output.truncated, "Git branch name exceeds the limit");
    let name = std::str::from_utf8(&output.bytes)?.trim_end_matches(['\n', '\r']);
    ensure!(
        name.starts_with("refs/heads/"),
        "Git HEAD does not identify a local branch"
    );
    Ok(Some(name.to_owned()))
}

pub(super) fn head(git: &Git<'_>) -> Result<Option<String>> {
    let output = git.read(&["rev-parse", "--verify", "--quiet", "HEAD"], 128, &[0, 1])?;
    if output.code == Some(1) {
        return Ok(None);
    }
    Ok(Some(object_id(&output.bytes)?.to_owned()))
}

pub(super) fn operation_in_progress(git: &Git<'_>) -> Result<bool> {
    for path in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_START",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
    ] {
        if git.dir.join(path).try_exists()? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(in crate::editor::workspace) fn change_stage(
    root: &Path,
    file: &ChangedFile,
    stage: bool,
    cancel: &AtomicBool,
) -> Result<()> {
    let mut git = Git::open(root, cancel)?;
    ensure!(
        !operation_in_progress(&git)?,
        "Finish the current Git operation first"
    );
    ensure!(
        if stage {
            file.unstaged()
        } else {
            file.staged()
        },
        "The selected file has no {} change",
        if stage { "unstaged" } else { "staged" },
    );
    let paths = change_paths(file, stage);
    if stage {
        return stage_paths(root, &mut git, paths);
    }
    unstage_paths(&mut git, paths)
}

fn unstage_paths<'a>(git: &mut Git<'_>, paths: impl IntoIterator<Item = &'a [u8]>) -> Result<()> {
    let mut spec = tempfile::tempfile()?;
    for path in paths {
        git_path(path)?;
        spec.write_all(path)?;
        spec.write_all(b"\0")?;
    }
    ensure!(spec.stream_position()? != 0, "No changes to unstage");
    spec.rewind()?;
    git.disable_filters()?;
    let mut command = git.query();
    if let Some(head) = head(&git)? {
        command.args(["reset", "--no-refresh", "--quiet", &head]);
    } else {
        command.args(["rm", "--cached", "--quiet", "--force", "--ignore-unmatch"]);
    }
    git.write(
        command
            .stdin(spec)
            .args(["--pathspec-from-file=-", "--pathspec-file-nul"]),
        4096,
    )?;
    Ok(())
}

pub(in crate::editor::workspace) fn stage_all(
    root: &Path,
    files: &[ChangedFile],
    cancel: &AtomicBool,
) -> Result<()> {
    change_all(root, files, true, cancel)
}

pub(in crate::editor::workspace) fn unstage_all(
    root: &Path,
    files: &[ChangedFile],
    cancel: &AtomicBool,
) -> Result<()> {
    change_all(root, files, false, cancel)
}

fn change_all(root: &Path, files: &[ChangedFile], stage: bool, cancel: &AtomicBool) -> Result<()> {
    let mut git = Git::open(root, cancel)?;
    ensure!(
        !operation_in_progress(&git)? && !files.iter().any(ChangedFile::conflicted),
        "Resolve conflicts or finish the current Git operation first"
    );
    let paths: BTreeSet<_> = files
        .iter()
        .filter(|file| {
            if stage {
                file.unstaged()
            } else {
                file.staged()
            }
        })
        .flat_map(|file| change_paths(file, stage))
        .collect();
    if stage {
        stage_paths(root, &mut git, paths)
    } else {
        unstage_paths(&mut git, paths)
    }
}

fn change_paths(file: &ChangedFile, stage: bool) -> impl Iterator<Item = &[u8]> {
    let previous = file
        .previous_path
        .as_deref()
        .filter(|_| file.status().as_bytes()[usize::from(stage)] == b'R');
    std::iter::once(file.path.as_slice()).chain(previous)
}

fn stage_paths<'a>(
    root: &Path,
    git: &mut Git<'_>,
    paths: impl IntoIterator<Item = &'a [u8]>,
) -> Result<()> {
    let mut spec = tempfile::tempfile()?;
    for path in paths {
        ensure!(
            can_stage_path(root, Path::new(&git_path(path)?))?,
            "Stage requires a file inside the project"
        );
        spec.write_all(path)?;
        spec.write_all(b"\0")?;
    }
    ensure!(spec.stream_position()? != 0, "No changes to stage");
    git.disable_filters()?;
    spec.rewind()?;
    let output = git.run(
        git.query()
            .stdin(spec.try_clone()?)
            .args(["check-attr", "-z", "--stdin", "filter"]),
        METADATA_CAP,
        &[0],
    )?;
    let mut attributes = records(metadata(&output)?);
    while let Some(_path) = attributes.next() {
        ensure!(
            attributes.next() == Some(b"filter"),
            "Invalid Git attribute name"
        );
        let value = attributes.next().context("Missing Git filter attribute")?;
        let value = std::str::from_utf8(value)?;
        ensure!(
            !git.has_filter(value),
            "This file uses a custom Git filter ({value}). Stage it with Git, then refresh."
        );
    }
    spec.rewind()?;
    git.write(
        git.query().stdin(spec).args([
            "add",
            "--all",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]),
        4096,
    )?;
    Ok(())
}

fn can_stage_path(root: &Path, path: &Path) -> Result<bool> {
    let candidate = root.join(path);
    match candidate.canonicalize() {
        Ok(resolved) => {
            if !resolved.starts_with(root) || candidate.symlink_metadata()?.is_dir() {
                return Ok(false);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    let prefix = path.parent().context("Missing Git path parent")?;
    for parent in prefix.ancestors() {
        match root.join(parent).canonicalize() {
            Ok(parent) => return Ok(parent.starts_with(root)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}

pub(in crate::editor::workspace) fn create_commit(
    root: &Path,
    review: &Review,
    message: &str,
    cancel: &AtomicBool,
) -> Result<String> {
    let message = message.trim();
    ensure!(!message.is_empty(), "Enter a commit message");
    ensure!(
        message.len() <= 16 * 1024 && !message.contains('\0'),
        "Invalid commit message"
    );
    ensure!(!review.staged.is_empty(), "Stage files before committing");
    let git = Git::open(root, cancel)?;
    check_commit_target(&git, review)?;

    // The reviewed index copy fixes the committed tree even if another Git client stages more changes.
    let mut index = tempfile::Builder::new()
        .prefix("zeph-index-")
        .tempfile_in(&git.dir)?;
    io::copy(
        &mut fs::File::open(git.dir.join("index"))?,
        index.as_file_mut(),
    )?;
    let index = index.into_temp_path();
    ensure!(
        staged_entries(&git, Some(&index))? == review.staged,
        "Staged changes changed. Refresh and review the staged files again."
    );
    let mut command = git.query();
    command
        .env("GIT_INDEX_FILE", git_path_arg(&index))
        .args(["-c", "core.splitIndex=false"]);
    let tree = git.write(command.arg("write-tree"), 128)?;
    let mut command = git.query();
    command.args(["commit-tree", object_id(&tree.bytes)?]);
    if let Some(head) = &review.head {
        command.args(["-p", head]);
    }
    let commit = git.write(command.args(["-m", message]), 128)?;
    let id = object_id(&commit.bytes)?;
    check_commit_target(&git, review)?;
    let zero = "0".repeat(id.len());
    git.write(
        git.query().args([
            "update-ref",
            "--no-deref",
            "-m",
            &format!("commit: {}", message.lines().next().unwrap_or_default()),
            &review.branch,
            id,
            review.head.as_deref().unwrap_or(&zero),
        ]),
        4096,
    )?;
    Ok(id.to_owned())
}

fn check_commit_target(git: &Git<'_>, review: &Review) -> Result<()> {
    ensure!(
        !operation_in_progress(git)?,
        "Finish the current Git operation first"
    );
    ensure!(
        branch_ref(git)?.as_deref() == Some(&review.branch) && head(git)? == review.head,
        "Git branch or HEAD changed. Refresh and review the staged files again."
    );
    Ok(())
}

fn object_id(bytes: &[u8]) -> Result<&str> {
    let id = std::str::from_utf8(bytes)?.trim_end_matches(['\n', '\r']);
    ensure!(is_id(id), "Invalid Git object ID");
    Ok(id)
}
