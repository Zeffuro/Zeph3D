use std::fs;

use super::*;
use crate::editor::assets::{intake, jobs::JobProgress};

#[test]
fn source_file_drop_preserves_text_and_existing_files_with_stable_names() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path().canonicalize()?;
    fs::create_dir_all(root.join("assets/script"))?;
    fs::write(root.join("assets/script/pulse.luau"), "keep")?;
    let outside = tempfile::tempdir()?;
    let outside = outside.path().canonicalize()?;
    let first = outside.join("Pulse.lua");
    let other = outside.join("Pulse.luau");
    let wgsl = outside.join("Unfinished.wgsl");
    fs::write(&first, "return function(")?;
    fs::write(&other, "return false\r\n")?;
    fs::write(&wgsl, "fn incomplete(")?;
    let run = |paths| {
        Ok::<_, anyhow::Error>(
            intake::stage(&root, paths, Default::default(), &JobProgress::default())?.install(),
        )
    };

    let report = run(vec![first.clone(), first.clone(), other.clone(), wgsl])?;
    assert!(
        report.source_files.errors.is_empty(),
        "{:?}",
        report.source_files.errors
    );
    assert!(
        report
            .source_files
            .files
            .iter()
            .map(|file| file.id.as_str())
            .eq(["script/pulse-2", "script/pulse-3", "shader/unfinished"])
    );
    assert_eq!(fs::read(root.join("assets/script/pulse.luau"))?, b"keep");
    assert_eq!(
        fs::read(root.join("assets/script/pulse-2.luau"))?,
        b"return function("
    );
    assert_eq!(
        fs::read(root.join("assets/script/pulse-3.luau"))?,
        b"return false\r\n"
    );
    assert_eq!(
        fs::read(root.join("assets/shader/unfinished.wgsl"))?,
        b"fn incomplete("
    );
    assert_eq!(fs::read(&first)?, b"return function(");
    assert!(
        run(vec![first, root.join("assets/script/pulse-2.luau")])?
            .source_files
            .files
            .iter()
            .map(|file| file.id.as_str())
            .eq(["script/pulse-2"])
    );
    Ok(())
}

#[test]
fn source_file_drop_never_clobbers_a_destination_created_after_staging() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path().canonicalize()?;
    fs::create_dir_all(root.join("assets/script"))?;
    let outside = tempfile::tempdir()?;
    let file = outside.path().join("late.luau");
    fs::write(&file, "return true")?;
    let install = intake::stage(
        &root,
        vec![file],
        Default::default(),
        &JobProgress::default(),
    )?;
    let target = root.join("assets/script/late.luau");
    fs::write(&target, "return false")?;
    let report = install.install();
    assert_eq!(report.source_files.files.len(), 0);
    assert!(report.source_files.errors[0].contains("without overwriting"));
    assert_eq!(fs::read(&target)?, b"return false");
    assert!(!root.join("assets/script/late-2.luau").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn source_file_drop_never_follows_a_linked_project_directory() -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path().canonicalize()?;
    let outside = tempfile::tempdir()?;
    let file = outside.path().join("unsafe.wgsl");
    fs::write(&file, "fn unsafe_shader() {}")?;
    fs::create_dir_all(root.join("assets"))?;
    std::os::unix::fs::symlink(outside.path(), root.join("assets/shader"))?;
    let report = intake::stage(
        &root,
        vec![file.clone()],
        Default::default(),
        &JobProgress::default(),
    )?
    .install();
    assert!(report.source_files.files.is_empty());
    assert!(report.source_files.errors[0].contains("points outside"));
    assert_eq!(fs::read(&file)?, b"fn unsafe_shader() {}");
    Ok(())
}
