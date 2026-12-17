use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use zeph_asset::AssetId;
use zeph_ui::{Layer, Layout};

use super::{IntakeReport, MAX_DROPPED_FILES, Options, stage};
use crate::editor::assets::{
    AssetBrowser, BrowserKind, DraggedAsset, Outcome,
    jobs::{Job, JobKind, JobResult},
};

pub(in crate::editor) struct ImportPlacement {
    pub document: PathBuf,
    pub scene: String,
    pub revision: u64,
    pub wayland_generation: Option<u64>,
    pub destination: ImportDestination,
}

pub(in crate::editor) enum ImportDestination {
    Model {
        point: [f32; 3],
        on_ground: bool,
    },
    UiImage {
        document: AssetId,
        layer: Layer,
        layout: Layout,
    },
}

pub(in crate::editor) struct PlacementIntake {
    pub asset: DraggedAsset,
    pub disposition: IntakeDisposition,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::editor) enum IntakeDisposition {
    Imported,
    Reused,
}

impl IntakeDisposition {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Imported => "Imported",
            Self::Reused => "Reused",
        }
    }
}

pub(in crate::editor) fn is_model_source(path: &Path) -> bool {
    BrowserKind::Mesh.accepts_import(path)
}

pub(in crate::editor) fn is_texture_source(path: &Path) -> bool {
    BrowserKind::Texture.accepts_import(path)
}

impl AssetBrowser {
    pub(in crate::editor::assets) fn start_intake(
        &mut self,
        paths: Vec<PathBuf>,
        cooker: Option<PathBuf>,
    ) -> Result<()> {
        self.queue_intake(paths, cooker, None)
    }

    pub(in crate::editor) fn start_placement_intake(
        &mut self,
        path: PathBuf,
        placement: ImportPlacement,
    ) -> Result<()> {
        self.queue_intake(vec![path], self.form.cooker_path(), Some(placement))
    }

    pub(in crate::editor) fn placing_import(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| job.kind == JobKind::PlaceModel)
    }

    pub(in crate::editor) fn placing_image_import(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| job.kind == JobKind::PlaceImage)
    }

    pub(in crate::editor) fn take_imported_placement(
        &mut self,
    ) -> Option<Result<(ImportPlacement, PlacementIntake), String>> {
        self.imported_placement.take()
    }

    pub(in crate::editor::assets) fn queue_intake(
        &mut self,
        paths: Vec<PathBuf>,
        cooker: Option<PathBuf>,
        placement: Option<ImportPlacement>,
    ) -> Result<()> {
        let has_model = paths.iter().any(|path| is_model_source(path));
        self.start_intake_with_options(paths, self.intake_options(cooker), placement)?;
        if has_model {
            self.form.texture_encoding = None;
        }
        Ok(())
    }

    pub(in crate::editor::assets) fn intake_options(&self, cooker: Option<PathBuf>) -> Options {
        Options {
            cooker,
            ask: self.ask_mesh_textures,
            texture_encoding: self.form.texture_encoding,
            settings: None,
        }
    }

    pub(in crate::editor::assets) fn start_intake_with_options(
        &mut self,
        paths: Vec<PathBuf>,
        options: Options,
        placement: Option<ImportPlacement>,
    ) -> Result<()> {
        ensure!(
            self.job.is_none(),
            "An asset job is already running. Drop the files again when it finishes."
        );
        ensure!(!paths.is_empty(), "Drop files from your file manager");
        ensure!(
            paths.len() <= MAX_DROPPED_FILES,
            "Drop at most {MAX_DROPPED_FILES} files at a time"
        );
        let kind = match placement.as_ref().map(|target| &target.destination) {
            Some(ImportDestination::Model { .. }) => {
                ensure!(
                    matches!(paths.as_slice(), [path] if is_model_source(path)),
                    "Drop one glTF or GLB model in the viewport"
                );
                JobKind::PlaceModel
            }
            Some(ImportDestination::UiImage { .. }) => {
                ensure!(
                    matches!(paths.as_slice(), [path] if is_texture_source(path)),
                    "Drop one PNG, JPEG or KTX2 texture on the UI Design canvas"
                );
                JobKind::PlaceImage
            }
            None if paths
                .iter()
                .all(|path| super::source_import::is_source(path)) =>
            {
                JobKind::SourceIntake
            }
            None => JobKind::Intake,
        };
        ensure!(
            kind == JobKind::SourceIntake
                || options
                    .cooker
                    .as_ref()
                    .is_none_or(|path| path.is_absolute()),
            "The cooker executable path must be absolute"
        );
        let root = self.root.clone();
        self.job = Some(Job::start(kind, move |progress| {
            Ok(JobResult::Intake {
                intake: Box::new(stage(&root, paths, options, progress)?),
                placement,
            })
        })?);
        self.outcome = Outcome::Ready;
        Ok(())
    }
}

impl IntakeReport {
    pub(in crate::editor::assets) fn placement(
        &self,
        target: ImportPlacement,
        root: &Path,
    ) -> Result<(ImportPlacement, PlacementIntake), String> {
        let is_model = matches!(&target.destination, ImportDestination::Model { .. });
        let asset_type = if is_model { "model" } else { "texture" };
        let (id, disposition) = match (self.imported.as_slice(), self.reused.as_slice()) {
            ([id], []) => (id, IntakeDisposition::Imported),
            ([], [id]) => (id, IntakeDisposition::Reused),
            _ => {
                return Err(self
                    .errors
                    .first()
                    .cloned()
                    .unwrap_or_else(|| format!("No {asset_type} was imported")));
            }
        };
        let namespace = id.as_str().split_once('/').map(|(namespace, _)| namespace);
        let kind = match (is_model, namespace) {
            (true, Some("mesh")) => BrowserKind::Mesh,
            (true, Some("anim")) => BrowserKind::Animation,
            (false, Some("texture")) => BrowserKind::Texture,
            _ => return Err(format!("{id} has no placeable {asset_type}")),
        };
        Ok((
            target,
            PlacementIntake {
                asset: DraggedAsset {
                    id: id.clone(),
                    kind,
                    project_root: root.to_owned(),
                },
                disposition,
            },
        ))
    }
}
