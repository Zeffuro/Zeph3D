use std::{io::Write, path::PathBuf, process::Stdio};

use super::*;

fn fixture_git(root: &Path, args: &[&str], input: Option<&[u8]>) -> Result<String> {
    let mut command = command(root);
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .args([
            "-c",
            "user.name=Zeph Tester",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    if let Some(input) = input {
        child
            .stdin
            .take()
            .context("missing fixture stdin")?
            .write_all(input)?;
    }
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn init(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    fs::create_dir(&path)?;
    let root = path.canonicalize()?;
    fixture_git(
        &root,
        &["init", "--quiet", "--initial-branch=main", "--template="],
        None,
    )?;
    fixture_git(&root, &["config", "core.autocrlf", "false"], None)?;
    Ok(root)
}

fn author(root: &Path) -> Result<()> {
    fixture_git(root, &["config", "user.name", "Zeph Tester"], None)?;
    fixture_git(
        root,
        &["config", "user.email", "test@example.invalid"],
        None,
    )?;
    Ok(())
}

fn changed(root: &Path, cancel: &AtomicBool, path: &[u8]) -> Result<ChangedFile> {
    snapshot(root, cancel)?
        .context("missing Git snapshot")?
        .files
        .into_iter()
        .find(|file| file.path == path)
        .context("missing changed file")
}

fn review(root: &Path, cancel: &AtomicBool) -> Result<Review> {
    snapshot(root, cancel)?
        .context("missing Git snapshot")?
        .review
        .context("missing staged review")
}

fn tree(root: &Path, path: &str, content: &[u8]) -> Result<String> {
    let blob = fixture_git(root, &["hash-object", "-w", "--stdin"], Some(content))?;
    let tree = format!("100644 blob {blob}\t{path}\n");
    fixture_git(root, &["mktree"], Some(tree.as_bytes()))
}

fn single_commit(root: &Path, path: &str, content: &[u8]) -> Result<String> {
    let tree = tree(root, path, content)?;
    fixture_git(root, &["read-tree", &tree], None)?;
    let id = fixture_git(
        root,
        &["commit-tree", &tree, "-m", "Project baseline"],
        None,
    )?;
    fixture_git(root, &["update-ref", "refs/heads/main", &id], None)?;
    fs::write(root.join(path), content)?;
    Ok(id)
}

#[test]
fn project_git_handles_root_history_renames_and_working_copy_details() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = init(dir.path(), "project")?;
    let cancel = AtomicBool::new(false);
    let old_name = "original.txt";
    let new_name = "new scène.txt";
    let old_text = b"authored baseline\n";
    let id = single_commit(&root, old_name, old_text)?;
    let renamed = tree(&root, new_name, old_text)?;
    fixture_git(&root, &["read-tree", &renamed], None)?;
    fs::rename(root.join(old_name), root.join(new_name))?;
    fs::write(root.join(new_name), b"authored change\n")?;
    fs::write(root.join("another scene.txt"), b"untracked change\n")?;
    let index = fs::read(root.join(".git/index"))?;
    let state = snapshot(&root, &cancel)?.context("missing Git snapshot")?;
    assert_eq!(state.branch.as_deref(), Some("main"));
    assert_eq!(state.head.as_deref(), Some(id.as_str()));
    assert_eq!(state.history.len(), 1);
    assert_eq!(state.history[0].id, id);
    assert_eq!(state.history[0].subject, "Project baseline");
    assert_eq!(state.files.len(), 2);
    let changed = state
        .files
        .iter()
        .find(|file| file.path == new_name.as_bytes())
        .context("missing renamed file")?;
    assert_eq!(changed.status(), "RM");
    assert_eq!(changed.previous_path.as_deref(), Some(old_name.as_bytes()));
    let patches = diff(&root, None, changed, &cancel)?;
    assert_eq!(patches.len(), 2);
    assert_eq!(patches[0].kind.label(), "Staged");
    assert!(patches[0].text.contains("rename from original.txt"));
    assert_eq!(patches[1].kind.label(), "Unstaged");
    assert!(patches[1].text.contains("+authored change"));

    let untracked = state
        .files
        .iter()
        .find(|file| file.status() == "??")
        .context("missing untracked file")?;
    assert!(
        diff(&root, None, untracked, &cancel)?[0]
            .text
            .contains("+untracked change")
    );
    let details = commit_details(&root, &id, &cancel)?;
    assert!(details.body.is_empty());
    assert!(!details.body_truncated);
    let committed = details.files;
    assert_eq!(committed.len(), 1);
    assert_eq!(committed[0].status(), "A");
    assert_eq!(committed[0].path, old_name.as_bytes());
    assert!(
        diff(&root, Some(&id), &committed[0], &cancel)?[0]
            .text
            .contains("+authored baseline")
    );
    assert_eq!(fs::read(root.join(".git/index"))?, index);
    Ok(())
}

#[test]
fn project_git_loads_commit_descriptions_by_hash_with_a_size_limit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = init(dir.path(), "project")?;
    let cancel = AtomicBool::new(false);
    let baseline = single_commit(&root, "scene.txt", b"first\n")?;
    let revised = tree(&root, "scene.txt", b"second\n")?;
    let message = "Rebuild room\n\nKeep café lighting.\n\nReview spawn points.\n";
    let id = fixture_git(
        &root,
        &["commit-tree", &revised, "-p", &baseline, "-F", "-"],
        Some(message.as_bytes()),
    )?;
    let details = commit_details(&root, &id, &cancel)?;
    assert_eq!(details.body, "Keep café lighting.\n\nReview spawn points.");
    assert!(!details.body_truncated);
    assert_eq!(details.files.len(), 1);
    assert_eq!(details.files[0].path, b"scene.txt");
    assert!(commit_details(&root, "HEAD", &cancel).is_err());

    let message = format!("Long description\n\n{}\n", "abcd".repeat(COMMIT_BODY_CAP));
    let long = fixture_git(
        &root,
        &["commit-tree", &revised, "-p", &id, "-F", "-"],
        Some(message.as_bytes()),
    )?;
    let details = commit_details(&root, &long, &cancel)?;
    assert_eq!(details.body.len(), COMMIT_BODY_CAP);
    assert!(details.body_truncated);
    assert!(details.files.is_empty());
    assert_eq!(fixture_git(&root, &["rev-parse", "HEAD"], None)?, baseline);
    Ok(())
}

#[test]
fn project_git_never_uses_ancestor_and_reports_unborn_or_linked_head() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = init(dir.path(), "engine")?;
    let cancel = AtomicBool::new(false);
    let state = snapshot(&root, &cancel)?.context("missing unborn snapshot")?;
    assert_eq!(state.branch.as_deref(), Some("main"));
    assert!(state.head.is_none() && state.history.is_empty());
    let id = single_commit(&root, "scene.json", b"base\n")?;
    let project = root.join("nested project");
    fs::create_dir(&project)?;
    assert!(snapshot(&project, &cancel)?.is_none());
    fs::write(project.join(".git"), "not a Git directory")?;
    assert!(snapshot(&project, &cancel).is_err());

    let other = dir.path().join("side worktree");
    fixture_git(
        &root,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            other.to_str().context("fixture path")?,
            &id,
        ],
        None,
    )?;
    let other = other.canonicalize()?;
    fs::write(
        other.join("scene.json"),
        b"only the linked worktree has this edit\n",
    )?;
    let state = snapshot(&other, &cancel)?.context("missing linked worktree snapshot")?;
    assert_eq!(state.branch, None);
    assert_eq!(state.history[0].id, id);
    assert_eq!(state.files.len(), 1);
    assert_eq!(state.files[0].path, b"scene.json");
    assert!(
        diff(&other, None, &state.files[0], &cancel)?[0]
            .text
            .contains("+only the linked worktree")
    );
    let state = snapshot(&root, &cancel)?.context("missing engine snapshot")?;
    assert_eq!(state.branch.as_deref(), Some("main"));
    assert!(state.files.iter().all(|file| file.path != b"scene.json"));

    fixture_git(&root, &["update-ref", "refs/heads/(detached)", &id], None)?;
    fixture_git(
        &root,
        &["symbolic-ref", "HEAD", "refs/heads/(detached)"],
        None,
    )?;
    let state = snapshot(&root, &cancel)?.context("missing named branch")?;
    assert_eq!(state.branch.as_deref(), Some("(detached)"));
    Ok(())
}

#[test]
fn project_git_ignores_configured_external_filters_and_caps_patch_output() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = init(dir.path(), "project")?;
    let cancel = AtomicBool::new(false);
    single_commit(&root, "tracked.txt", b"original\n")?;
    fs::write(
        root.join(".gitattributes"),
        "*.txt filter=preview diff=preview\n",
    )?;
    for (key, value) in [
        ("filter.preview.clean", "echo clean > .git/filter-ran; cat"),
        (
            "filter.preview.process",
            "echo process > .git/process-ran; false",
        ),
        ("filter.preview.required", "true"),
        (
            "diff.preview.textconv",
            "echo textconv > .git/textconv-ran; cat",
        ),
        ("diff.external", "echo external > .git/external-ran; cat"),
    ] {
        fixture_git(&root, &["config", key, value], None)?;
    }
    fs::write(root.join("tracked.txt"), "replacement\n".repeat(8000))?;
    let state = snapshot(&root, &cancel)?.context("missing Git snapshot")?;
    assert!(state.filters_disabled);
    let file = state
        .files
        .iter()
        .find(|file| file.path == b"tracked.txt")
        .context("missing tracked edit")?;
    let patches = diff(&root, None, file, &cancel)?;
    assert!(patches[0].truncated);
    assert_eq!(patches[0].text.len(), PATCH_CAP);
    assert!(patches[0].text.contains("+replacement"));
    for file in ["filter-ran", "process-ran", "textconv-ran", "external-ran"] {
        assert!(!root.join(".git").join(file).exists());
    }
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let error = snapshot(&root, &cancel)
        .err()
        .context("Git read should be canceled")?;
    assert!(error.to_string().contains("canceled"));
    Ok(())
}

#[test]
fn project_git_commits_the_reviewed_index_and_preserves_later_working_edits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = init(dir.path(), "project")?;
    let cancel = AtomicBool::new(false);
    author(&root)?;
    let project = "new scène.txt";
    fs::write(root.join(project), b"saved project\n")?;
    fs::write(
        root.join("previously staged.txt"),
        b"staged outside editor\n",
    )?;
    fs::write(root.join("keep working.txt"), b"unstaged file\n")?;
    fixture_git(&root, &["add", "--", "previously staged.txt"], None)?;
    let file = changed(&root, &cancel, project.as_bytes())?;
    change_stage(&root, &file, true, &cancel)?;
    change_stage(
        &root,
        &changed(&root, &cancel, project.as_bytes())?,
        false,
        &cancel,
    )?;
    assert_eq!(changed(&root, &cancel, project.as_bytes())?.status(), "??");
    let initial = review(&root, &cancel)?;
    change_stage(&root, &file, true, &cancel)?;
    let error = create_commit(&root, &initial, "Commit a stale selection", &cancel)
        .err()
        .context("stale staging was accepted")?;
    assert!(error.to_string().contains("Staged changes changed"));
    let reviewed = review(&root, &cancel)?;
    let index = fs::read(root.join(".git/index"))?;
    fs::write(root.join(project), b"later project edit\n")?;

    let hooks = root.join(".git/hooks");
    fs::create_dir_all(&hooks)?;
    let hook = hooks.join("reference-transaction");
    let marker = root.join(".git/hook-ran");
    fs::write(&hook, "#!/bin/sh\necho ran > .git/hook-ran\nexit 1\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
    }
    fixture_git(&root, &["config", "core.hooksPath", ".git/hooks"], None)?;
    #[cfg(unix)]
    {
        assert!(fixture_git(&root, &["hook", "run", "reference-transaction"], None).is_err());
        fs::remove_file(&marker)?;
    }

    let id = create_commit(
        &root,
        &reviewed,
        "Author project\n\nKeep working edits",
        &cancel,
    )?;
    assert_eq!(fs::read(root.join(".git/index"))?, index);
    assert!(!marker.exists());
    let state = snapshot(&root, &cancel)?.context("missing Git snapshot")?;
    assert_eq!(state.history[0].id, id);
    assert_eq!(state.history[0].subject, "Author project");
    assert_eq!(state.files.len(), 2);
    assert_eq!(changed(&root, &cancel, project.as_bytes())?.status(), ".M");
    assert_eq!(changed(&root, &cancel, b"keep working.txt")?.status(), "??");
    let files = commit_details(&root, &id, &cancel)?.files;
    assert_eq!(files.len(), 2);
    assert!(
        files
            .iter()
            .any(|file| file.path == b"previously staged.txt")
    );
    let added = files
        .iter()
        .find(|file| file.path == project.as_bytes())
        .context("missing committed project")?;
    assert!(
        diff(&root, Some(&id), added, &cancel)?[0]
            .text
            .contains("+saved project")
    );
    let error = create_commit(&root, &reviewed, "Repeat commit", &cancel)
        .err()
        .context("old HEAD was accepted")?;
    assert!(error.to_string().contains("Git branch or HEAD changed"));
    Ok(())
}

#[test]
fn project_git_preserves_index_when_a_filtered_file_cannot_be_staged() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = init(dir.path(), "project")?;
    let cancel = AtomicBool::new(false);
    single_commit(&root, "tracked.txt", b"before\n")?;
    fs::write(root.join("tracked.txt"), b"after\n")?;
    fs::write(root.join(".gitattributes"), "*.txt filter=preview\n")?;
    fixture_git(
        &root,
        &[
            "config",
            "filter.preview.clean",
            "echo ran > .git/filter-ran; cat",
        ],
        None,
    )?;
    let index = fs::read(root.join(".git/index"))?;
    let file = changed(&root, &cancel, b"tracked.txt")?;
    let error = change_stage(&root, &file, true, &cancel)
        .err()
        .context("custom clean filter was allowed")?;
    assert!(error.to_string().contains("custom Git filter"));
    assert_eq!(fs::read(root.join(".git/index"))?, index);
    let files = snapshot(&root, &cancel)?
        .context("missing Git snapshot")?
        .files;
    let error = stage_all(&root, &files, &cancel).unwrap_err();
    assert!(error.to_string().contains("custom Git filter"));
    assert_eq!(fs::read(root.join(".git/index"))?, index);
    assert!(!root.join(".git/filter-ran").exists());
    Ok(())
}

#[test]
fn project_git_stages_reviewed_paths_together_without_staging_newly_seen_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = init(dir.path(), "project")?;
    let cancel = AtomicBool::new(false);
    let id = single_commit(&root, "delete.txt", b"baseline\n")?;
    fs::remove_file(root.join("delete.txt"))?;
    fs::write(root.join("[scène].txt"), b"new file\n")?;
    fs::write(root.join("both.txt"), b"previously staged\n")?;
    fixture_git(&root, &["add", "--", "both.txt"], None)?;
    fs::write(root.join("both.txt"), b"latest work\n")?;
    let files = snapshot(&root, &cancel)?
        .context("missing Git snapshot")?
        .files;
    fs::write(root.join("newer.txt"), b"only seen after refresh\n")?;

    stage_all(&root, &files, &cancel)?;

    let state = snapshot(&root, &cancel)?.context("missing Git snapshot")?;
    assert_eq!(state.head.as_deref(), Some(id.as_str()));
    assert!(state.review.is_some());
    for (path, status) in [
        ("delete.txt", "D."),
        ("[scène].txt", "A."),
        ("both.txt", "A."),
        ("newer.txt", "??"),
    ] {
        let file = state.files.iter().find(|file| file.path == path.as_bytes());
        assert_eq!(file.map(ChangedFile::status), Some(status), "{path}");
    }
    assert_eq!(
        fixture_git(&root, &["show", ":both.txt"], None)?,
        "latest work"
    );
    Ok(())
}

#[test]
fn project_git_unstages_reviewed_paths_on_initial_and_existing_branches() -> Result<()> {
    for existing in [false, true] {
        let dir = tempfile::tempdir()?;
        let root = init(dir.path(), "project")?;
        let cancel = AtomicBool::new(false);
        let head = if existing {
            Some(single_commit(&root, "tracked.txt", b"baseline\n")?)
        } else {
            None
        };
        fs::write(root.join("tracked.txt"), b"working change\n")?;
        fs::write(root.join("[scène].txt"), b"new file\n")?;
        let project = snapshot(&root, &cancel)?.context("missing Git snapshot")?;
        stage_all(&root, &project.files, &cancel)?;
        let staged = snapshot(&root, &cancel)?.context("missing Git snapshot")?;
        fs::write(root.join("external.txt"), b"staged elsewhere\n")?;
        fixture_git(&root, &["add", "--", "external.txt"], None)?;

        unstage_all(&root, &staged.files, &cancel)?;

        let state = snapshot(&root, &cancel)?.context("missing Git snapshot")?;
        assert_eq!(state.head, head);
        assert_eq!(fs::read(root.join("tracked.txt"))?, b"working change\n");
        assert_eq!(fs::read(root.join("[scène].txt"))?, b"new file\n");
        let staged: Vec<_> = state.files.iter().filter(|file| file.staged()).collect();
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].path, b"external.txt");
    }
    Ok(())
}

#[test]
fn cooked_asset_diff_reads_the_displayed_git_versions() -> Result<()> {
    use zeph_asset::{Asset, AssetId, encode};

    let dir = tempfile::tempdir()?;
    let root = init(dir.path(), "project")?;
    let cancel = AtomicBool::new(false);
    let asset = Asset::decode(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../projects/showcase/assets/texture/checker.zasset"
    )))?;
    let fixture = |name: &str| {
        encode(
            &AssetId::parse(name)?,
            asset.kind,
            asset.schema_version,
            &asset.dependencies,
            asset.payload,
        )
    };
    let asset_id = |version: &AssetVersion| match version {
        AssetVersion::Summary(rows) => rows
            .iter()
            .find(|(key, _)| *key == "Asset ID")
            .expect("asset ID")
            .1
            .clone(),
        AssetVersion::Absent => panic!("missing asset"),
        AssetVersion::Unavailable(error) => panic!("{error}"),
    };
    let name = "font atlas.zasset";
    let head = single_commit(&root, name, &fixture("texture/original")?)?;
    fs::write(root.join(name), fixture("texture/staging")?)?;
    fixture_git(&root, &["add", "--", name], None)?;
    fs::write(root.join(name), fixture("texture/working")?)?;
    let file = changed(&root, &cancel, name.as_bytes())?;
    let changes = diff(&root, None, &file, &cancel)?;
    let staged = changes
        .iter()
        .find(|patch| patch.kind == PatchKind::Staged)
        .and_then(|patch| patch.asset.as_ref())
        .context("no staged asset comparison")?;
    let unstaged = changes
        .iter()
        .find(|patch| patch.kind == PatchKind::Unstaged)
        .and_then(|patch| patch.asset.as_ref())
        .context("no working asset comparison")?;
    assert_eq!(asset_id(&staged.before), "texture/original");
    assert_eq!(asset_id(&staged.after), "texture/staging");
    assert_eq!(asset_id(&unstaged.before), "texture/staging");
    assert_eq!(asset_id(&unstaged.after), "texture/working");
    let files = commit_details(&root, &head, &cancel)?.files;
    let history = diff(&root, Some(&head), &files[0], &cancel)?;
    let added = history[0]
        .asset
        .as_ref()
        .context("no history asset comparison")?;
    assert!(matches!(added.before, AssetVersion::Absent));
    assert_eq!(asset_id(&added.after), "texture/original");
    Ok(())
}

#[test]
fn project_git_commits_linked_worktree_and_rejects_reused_git_marker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = init(dir.path(), "project")?;
    let cancel = AtomicBool::new(false);
    author(&root)?;
    let id = single_commit(&root, "scene.json", b"baseline\n")?;
    let worktree = dir.path().join("side worktree");
    fixture_git(
        &root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "side",
            worktree.to_str().context("fixture path")?,
        ],
        None,
    )?;
    let worktree = worktree.canonicalize()?;
    fs::write(worktree.join("scene.json"), b"new linked scene\n")?;
    let file = changed(&worktree, &cancel, b"scene.json")?;
    change_stage(&worktree, &file, true, &cancel)?;
    let staged = review(&worktree, &cancel)?;

    let unrelated = root.join("unrelated");
    fs::create_dir(&unrelated)?;
    let unrelated = unrelated.canonicalize()?;
    fs::copy(worktree.join(".git"), unrelated.join(".git"))?;
    assert!(snapshot(&unrelated, &cancel).is_err());
    assert!(change_stage(&unrelated, &file, true, &cancel).is_err());
    assert!(create_commit(&unrelated, &staged, "Wrong repository", &cancel).is_err());

    let linked = create_commit(&worktree, &staged, "Linked scene", &cancel)?;
    assert_eq!(
        fixture_git(&root, &["rev-parse", "refs/heads/side"], None)?,
        linked,
    );
    assert_eq!(fixture_git(&root, &["rev-parse", "HEAD"], None)?, id);
    assert_eq!(fs::read(root.join("scene.json"))?, b"baseline\n");
    assert_eq!(
        fs::read(worktree.join("scene.json"))?,
        b"new linked scene\n"
    );
    Ok(())
}
