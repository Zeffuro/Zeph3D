use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, RecvTimeoutError},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use zeph_asset::AssetId;

use super::{
    AssetBrowser,
    jobs::{JobProgress, check_regular, project_root},
};
use crate::editor::preferences::unique_map;

const FILE: &str = "zeph-import.json";
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(in crate::editor) enum Encoding {
    #[default]
    Auto,
    Rgba8,
    Balanced,
    Uastc,
    Etc1s,
}

impl Encoding {
    const ALL: [Self; 5] = [
        Self::Auto,
        Self::Rgba8,
        Self::Balanced,
        Self::Uastc,
        Self::Etc1s,
    ];

    pub(super) fn argument(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Rgba8 => "rgba8",
            Self::Balanced => "balanced",
            Self::Uastc => "uastc",
            Self::Etc1s => "etc1s",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Rgba8 => "Lossless (RGBA8)",
            Self::Balanced => "Balanced",
            Self::Uastc => "UASTC",
            Self::Etc1s => "ETC1S",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Auto => {
                "Compress suitable large, opaque color maps when an encoder is available. Keep other maps lossless."
            }
            Self::Rgba8 => "Keep all maps lossless. Uses more memory.",
            Self::Balanced => {
                "Compress color maps with UASTC and keep data maps lossless. Requires KTX."
            }
            Self::Uastc => "Compress all maps at high quality. Requires KTX.",
            Self::Etc1s => {
                "Favor small files. Fine details and normal maps can lose quality. Requires KTX."
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u32,
    mesh_textures: Encoding,
    #[serde(
        default,
        deserialize_with = "unique_map",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    mesh_overrides: BTreeMap<String, Encoding>,
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Ok(_) => check_regular(path)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "{FILE} is too large");
    Ok(Some(bytes))
}

pub(super) struct Project {
    path: PathBuf,
    original: Option<Vec<u8>>,
    settings: Settings,
}

impl Project {
    pub(super) fn load(root: &Path) -> Result<Self> {
        let path = root.join(FILE);
        let original = read(&path).with_context(|| format!("Read {FILE}"))?;
        let settings = match &original {
            Some(bytes) => {
                serde_json::from_slice(bytes).with_context(|| format!("Parse {FILE}"))?
            }
            None => Settings {
                version: 1,
                mesh_textures: Encoding::Auto,
                mesh_overrides: BTreeMap::new(),
            },
        };
        ensure!(settings.version == 1, "Unsupported {FILE} version");
        for id in settings.mesh_overrides.keys() {
            ensure!(
                id.starts_with("mesh/") && AssetId::parse(id).is_ok(),
                "Invalid mesh ID in {FILE}"
            );
        }
        Ok(Self {
            path,
            original,
            settings,
        })
    }

    pub(super) fn reimport(&self, id: &AssetId) -> Encoding {
        self.settings
            .mesh_overrides
            .get(id.as_str())
            .copied()
            .unwrap_or(self.settings.mesh_textures)
    }

    pub(super) fn verify(&self) -> Result<()> {
        ensure!(
            read(&self.path)? == self.original,
            "{FILE} changed on disk. Retry import."
        );
        Ok(())
    }

    fn prepare(self) -> Result<Update> {
        let mut bytes = serde_json::to_vec_pretty(&self.settings)?;
        bytes.push(b'\n');
        ensure!(bytes.len() as u64 <= MAX_BYTES, "{FILE} is too large");
        let file = stage(&self.path, &bytes)?;
        Ok(Update {
            project: self,
            file,
            bytes,
        })
    }
}

fn stage(path: &Path, bytes: &[u8]) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(path.parent().context("Missing project root")?)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub(super) struct Update {
    project: Project,
    file: NamedTempFile,
    bytes: Vec<u8>,
}

impl Update {
    fn install(self) -> Result<()> {
        self.publish(|| Ok(()))
    }

    pub(super) fn publish<T>(self, install: impl FnOnce() -> Result<T>) -> Result<T> {
        let path = &self.project.path;
        let previous = self
            .project
            .original
            .as_deref()
            .map(|bytes| stage(path, bytes))
            .transpose()?;
        self.project.verify()?;
        if previous.is_some() {
            self.file.persist(path)
        } else {
            self.file.persist_noclobber(path)
        }
        .with_context(|| format!("Save {FILE}"))?;
        install().map_err(|error| {
            let restore = || -> Result<()> {
                ensure!(
                    read(path)?.as_deref() == Some(self.bytes.as_slice()),
                    "{FILE} changed during import"
                );
                if let Some(previous) = previous {
                    previous.persist(path)?;
                } else {
                    fs::remove_file(path)?;
                }
                Ok(())
            };
            match restore() {
                Ok(()) => error,
                Err(rollback) => error.context(format!("Could not restore {FILE}: {rollback:#}")),
            }
        })
    }
}

pub(super) struct NewMesh {
    choice: Option<Encoding>,
    previous: Option<Encoding>,
    default: Encoding,
    pub(super) encoding: Encoding,
}

impl NewMesh {
    pub(super) fn resolve(project: &Project, id: &AssetId, choice: Option<Encoding>) -> Self {
        Self {
            choice,
            default: project.settings.mesh_textures,
            previous: project.settings.mesh_overrides.get(id.as_str()).copied(),
            encoding: choice.unwrap_or(project.settings.mesh_textures),
        }
    }

    pub(super) fn prepare(&self, root: &Path, id: &AssetId) -> Result<Option<Update>> {
        let mut project = Project::load(root)?;
        ensure!(
            project.settings.mesh_textures == self.default,
            "The project texture default changed. Retry import."
        );
        let overrides = &mut project.settings.mesh_overrides;
        ensure!(
            overrides.get(id.as_str()).copied() == self.previous,
            "Texture override for {id} changed. Retry import."
        );
        if self.previous == self.choice {
            return Ok(None);
        }
        if let Some(choice) = self.choice {
            overrides.insert(id.to_string(), choice);
        } else {
            overrides.remove(id.as_str());
        }
        project.prepare().map(Some)
    }
}

#[derive(Default)]
pub(super) struct Panel {
    current: Option<Result<Encoding>>,
}

impl AssetBrowser {
    pub(in crate::editor) fn show_texture_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Static mesh textures");
        let current = self.texture_settings.current.get_or_insert_with(|| {
            Ok(Project::load(&project_root(&self.root)?)?
                .settings
                .mesh_textures)
        });
        match current {
            Ok(loaded) => {
                let mut selected = *loaded;
                egui::ComboBox::from_label("Project default")
                    .selected_text(selected.label())
                    .show_ui(ui, |ui| {
                        for item in Encoding::ALL {
                            ui.selectable_value(&mut selected, item, item.label());
                        }
                    });
                if selected != *loaded {
                    *current = (|| {
                        let mut project = Project::load(&project_root(&self.root)?)?;
                        ensure!(
                            project.settings.mesh_textures == *loaded,
                            "Project default changed on disk. Reload first."
                        );
                        project.settings.mesh_textures = selected;
                        project.prepare()?.install()?;
                        Ok(selected)
                    })();
                }
                ui.weak(selected.description());
                ui.label("Changes save immediately and apply on import or reimport. Individual overrides take priority.");
                ui.weak("To choose each time, open Preferences → Imports.");
            }
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("{error:#}"));
            }
        }
        if ui.button("Reload import settings").clicked() {
            self.texture_settings.current = None;
        }
    }
}

pub(super) fn choose(ui: &mut egui::Ui, value: &mut Option<Encoding>, default: Option<Encoding>) {
    let label = default.map_or_else(
        || "Project default".to_owned(),
        |d| format!("Project default ({})", d.label()),
    );
    egui::ComboBox::from_label("Mesh textures")
        .selected_text(value.map_or_else(|| label.clone(), |choice| choice.label().to_owned()))
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, &label);
            for item in Encoding::ALL {
                ui.selectable_value(value, Some(item), item.label());
            }
        });
    if let Some(choice) = value.or(default) {
        ui.weak(choice.description());
    }
}

pub(super) struct Prompt {
    choice: Option<Encoding>,
    default: Encoding,
    file: String,
    answer: mpsc::Sender<Option<Encoding>>,
}

pub(super) fn ask(
    project: &Project,
    path: &Path,
    choice: Option<Encoding>,
    progress: &JobProgress,
) -> Result<Option<Encoding>> {
    let default = project.settings.mesh_textures;
    let (answer, response) = mpsc::channel();
    *progress.texture_prompt.lock().expect("texture prompt") = Some(Prompt {
        choice,
        default,
        answer,
        file: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    });
    loop {
        progress.check()?;
        match response.recv_timeout(Duration::from_millis(50)) {
            Ok(choice) => return Ok(choice),
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("Mesh import cancelled"),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

impl AssetBrowser {
    pub(in crate::editor) fn show_texture_prompt(&self, ctx: &egui::Context) -> bool {
        let Some(job) = self.job.as_ref().filter(|job| !job.progress.cancelled()) else {
            return false;
        };
        let mut pending = job.progress.texture_prompt.lock().expect("texture prompt");
        let Some(prompt) = pending.as_mut() else {
            return false;
        };
        let modal = egui::Modal::new(egui::Id::new("mesh-import-textures")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 32.0).clamp(200.0, 360.0));
            ui.heading("Import mesh textures");
            ui.label(&prompt.file);
            ui.weak("Applies to all new static meshes in this import.");
            choose(ui, &mut prompt.choice, Some(prompt.default));
            ui.horizontal(|ui| (ui.button("Import").clicked(), ui.button("Cancel").clicked()))
                .inner
        });
        let (import, cancel) = modal.inner;
        if import {
            let _ = prompt.answer.send(prompt.choice);
            *pending = None;
        } else if cancel || modal.should_close() {
            job.cancel();
            *pending = None;
        }
        true
    }
}

#[cfg(test)]
mod tests;
