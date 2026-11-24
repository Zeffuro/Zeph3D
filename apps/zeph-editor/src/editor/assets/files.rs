use std::{
    ffi::OsStr,
    fs,
    path::{Component, Path, PathBuf},
    sync::mpsc::TryRecvError,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::{
    AssetBrowser,
    jobs::{Job, JobKind, JobProgress, JobResult, project_root},
    row_actions::SceneCreation,
    view::{asset_type_label, path_label, row, row_height},
};

const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 32;
const MAX_PATH: usize = 1024;

#[derive(Default)]
pub(super) struct Browser {
    pub path: PathBuf,
    pub file: Option<PathBuf>,
    generation: Option<u64>,
    listing: Folder,
    job: Option<Job>,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct Folder {
    entries: Vec<Entry>,
    truncated: bool,
}

struct Entry {
    path: PathBuf,
    directory: bool,
}

impl Browser {
    fn request(&mut self, root: &Path, path: PathBuf, generation: u64) {
        self.job = None;
        if self.path != path {
            self.path = path;
            self.file = None;
            self.listing = Folder::default();
        }
        self.error = None;
        self.generation = Some(generation);
        let root = root.to_owned();
        let path = self.path.clone();
        match Job::start(JobKind::Folder, move |progress| {
            Ok(JobResult::Folder(read_folder(&root, &path, progress)?))
        }) {
            Ok(job) => self.job = Some(job),
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(job) = &self.job else {
            return false;
        };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Folder reader stopped")),
        };
        self.job = None;
        match result {
            Ok(JobResult::Folder(listing)) => {
                if self.file.as_ref().is_some_and(|path| {
                    !listing
                        .entries
                        .iter()
                        .any(|entry| &entry.path == path && !entry.directory)
                }) {
                    self.file = None;
                }
                self.listing = listing;
            }
            Ok(_) => unreachable!("file browser owns its folder jobs"),
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                self.listing = Folder::default();
                self.file = None;
            }
        }
        true
    }
}

impl AssetBrowser {
    pub(super) fn show_files(&mut self, ui: &mut egui::Ui, create: &mut SceneCreation) {
        if self.files.generation != Some(self.scan_generation) {
            self.reload_folder();
        }
        let home = PathBuf::new();
        let mut navigate = None;
        ui.horizontal(|ui| {
            let parent = self.files.path.parent();
            if ui
                .add_enabled(parent.is_some(), egui::Button::new("Up"))
                .clicked()
            {
                navigate = parent.map(Path::to_owned);
            }
            if ui.selectable_label(parent.is_none(), "Project").clicked() && parent.is_some() {
                navigate = Some(home);
            }
            if parent.is_some() {
                ui.add(egui::Label::new(path_label(&self.files.path)).truncate());
            }
        });
        if self.files.job.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
            ui.spinner();
        } else if let Some(error) = &self.files.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        } else if self.files.listing.entries.is_empty() {
            ui.weak("Empty folder");
        }
        if self.files.listing.truncated {
            ui.weak("Folder listing limit reached");
        }
        let height = row_height(ui);
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt(("project-files", &self.root, &self.files.path))
            .auto_shrink([false, true])
            .show_rows(ui, height, self.files.listing.entries.len(), |ui, rows| {
                for position in rows {
                    let entry = &self.files.listing.entries[position];
                    let number = self.index.find(&entry.path);
                    let selected = self.selected.as_ref() == Some(&entry.path)
                        || self.files.file.as_ref() == Some(&entry.path);
                    let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
                    let kind = if entry.directory {
                        "Folder".into()
                    } else if let Some(number) = number {
                        let file = &self.index.files[number];
                        asset_type_label(file.kind, file.source, self.index.problems[number])
                    } else {
                        file_type_label(&entry.path).into()
                    };
                    let sense = number.map_or(egui::Sense::click(), |row| self.asset_sense(row));
                    let response = ui
                        .push_id(&entry.path, |ui| {
                            row(ui, height, selected, &name, &kind, sense)
                        })
                        .inner;
                    let response = if let Some(number) = number {
                        self.asset_response(response, number, create)
                    } else {
                        response.on_hover_text(path_label(&entry.path))
                    };
                    if response.clicked() || response.double_clicked() {
                        clicked = Some((position, response.double_clicked()));
                    }
                }
            });
        if let Some((position, details)) = clicked {
            let entry = &self.files.listing.entries[position];
            if entry.directory {
                navigate = Some(entry.path.clone());
            } else {
                let path = entry.path.clone();
                let indexed = self.index.find(&path).is_some();
                self.files.file = (!indexed).then(|| path.clone());
                if let Err(error) = self.select(indexed.then_some(path)) {
                    self.failure(error);
                }
                self.details_open |= details;
            }
        }
        if let Some(path) = navigate {
            self.details_open = false;
            self.files.request(&self.root, path, self.scan_generation);
        }
    }

    pub(super) fn reload_folder(&mut self) {
        self.files
            .request(&self.root, self.files.path.clone(), self.scan_generation);
    }
}

pub(super) fn file_type_label(path: &Path) -> String {
    path.extension()
        .and_then(OsStr::to_str)
        .filter(|extension| !extension.is_empty())
        .map_or_else(
            || "File".into(),
            |extension| format!("{} file", extension.to_uppercase()),
        )
}

fn read_folder(root: &Path, folder: &Path, progress: &JobProgress) -> Result<Folder> {
    ensure!(
        folder
            .components()
            .all(|part| matches!(part, Component::Normal(name) if !excluded(name)))
            && folder.components().count() <= MAX_DEPTH,
        "Expected a project-relative folder"
    );
    let root = project_root(root)?;
    let absolute = root.join(folder);
    ensure!(
        absolute.symlink_metadata()?.is_dir() && absolute.canonicalize()? == absolute,
        "Expected an ordinary project folder"
    );
    let mut listing = Folder::default();
    for (number, entry) in fs::read_dir(&absolute)?.enumerate() {
        progress.check()?;
        if number == MAX_ENTRIES {
            listing.truncated = true;
            break;
        }
        let entry = entry.context("Read project directory entry")?;
        let name = entry.file_name();
        if excluded(&name) {
            continue;
        }
        let path = folder.join(name);
        if path.to_str().is_none_or(|path| path.len() > MAX_PATH) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_file() || (kind.is_dir() && folder.components().count() < MAX_DEPTH) {
            listing.entries.push(Entry {
                path,
                directory: kind.is_dir(),
            });
        }
    }
    listing.entries.sort_unstable_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(listing)
}

fn excluded(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return true;
    };
    name.starts_with('.')
        || ["target", "build", "dist", "node_modules"]
            .iter()
            .any(|excluded| name.eq_ignore_ascii_case(excluded))
        || name.ends_with(".zeph-editor-draft")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_folder_lists_empty_folders_and_regular_files_with_safe_boundaries() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        for folder in ["docs/empty", "assets", ".dev_docs", "target", "docs/BUILD"] {
            fs::create_dir_all(root.join(folder))?;
        }
        for file in ["project.json", "docs/Guide.md", "project.zeph-editor-draft"] {
            fs::write(root.join(file), b"")?;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("../target", root.join("docs/link"))?;
        let progress = JobProgress::default();
        let entries = |folder: &str| -> Result<_> {
            let listing = read_folder(root, Path::new(folder), &progress)?;
            assert!(!listing.truncated);
            Ok(listing
                .entries
                .into_iter()
                .map(|entry| (entry.path, entry.directory))
                .collect::<Vec<_>>())
        };
        assert_eq!(
            entries("")?,
            vec![
                ("assets".into(), true),
                ("docs".into(), true),
                ("project.json".into(), false)
            ]
        );
        assert_eq!(
            entries("docs")?,
            vec![
                (Path::new("docs").join("empty"), true),
                (Path::new("docs").join("Guide.md"), false)
            ]
        );
        assert!(entries("docs/empty")?.is_empty());
        for forbidden in [
            "..",
            "docs/../assets",
            ".dev_docs",
            "target",
            "docs/BUILD",
            "docs/link",
        ] {
            assert!(entries(forbidden).is_err(), "allowed {forbidden}");
        }
        Ok(())
    }
}
