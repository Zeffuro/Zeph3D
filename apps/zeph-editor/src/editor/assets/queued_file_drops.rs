use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};

use super::{AssetBrowser, ImportPlacement, intake::MAX_DROPPED_FILES};

const MAX_PENDING_DROPS: usize = 16;

pub(super) struct QueuedFileDrop {
    paths: Vec<PathBuf>,
    cooker: Option<PathBuf>,
    placement: Option<ImportPlacement>,
    generation: u64,
}

impl AssetBrowser {
    pub(in crate::editor::assets) fn submit_intake_file_drop(
        &mut self,
        paths: Vec<PathBuf>,
        cooker: Option<PathBuf>,
        generation: Option<u64>,
    ) -> Result<()> {
        let Some(generation) =
            generation.filter(|_| self.is_busy() || self.has_queued_file_drops())
        else {
            return self.start_intake(paths, cooker);
        };
        ensure!(!paths.is_empty(), "Drop files from your file manager");
        ensure!(
            paths.len() <= MAX_DROPPED_FILES,
            "Drop at most {MAX_DROPPED_FILES} files at a time"
        );
        self.defer_file_drop(QueuedFileDrop {
            paths,
            cooker,
            placement: None,
            generation,
        })
    }

    pub(in crate::editor) fn submit_placement_file_drop(
        &mut self,
        path: PathBuf,
        placement: ImportPlacement,
    ) -> Result<()> {
        let Some(generation) = placement
            .wayland_generation
            .filter(|_| self.is_busy() || self.has_queued_file_drops())
        else {
            return self.start_placement_intake(path, placement);
        };
        self.defer_file_drop(QueuedFileDrop {
            paths: vec![path],
            cooker: self.form.cooker_path(),
            placement: Some(placement),
            generation,
        })
    }

    fn defer_file_drop(&mut self, drop: QueuedFileDrop) -> Result<()> {
        ensure!(
            self.file_drops.len() < MAX_PENDING_DROPS,
            "The file drop queue is full"
        );
        self.file_drops.push_back(drop);
        Ok(())
    }

    pub(in crate::editor) fn has_queued_file_drops(&self) -> bool {
        !self.file_drops.is_empty()
    }

    pub(in crate::editor) fn next_queued_placement(&self) -> Option<&ImportPlacement> {
        self.file_drops.front()?.placement.as_ref()
    }

    pub(in crate::editor) fn advance_queued_drop_revision(
        &mut self,
        document: &Path,
        scene: &str,
        before: u64,
        after: u64,
    ) {
        // Only a successful file placement may advance another drop's captured revision.
        for drop in &mut self.file_drops {
            if let Some(target) = &mut drop.placement
                && target.document == document
                && target.scene == scene
                && target.revision == before
            {
                target.revision = after;
            }
        }
    }

    pub(in crate::editor) fn start_queued_file_drop(
        &mut self,
        document: Option<&Path>,
        scene: &str,
        revision: u64,
        destination_ready: bool,
    ) -> Result<()> {
        if self.is_busy() {
            return Ok(());
        }
        let Some(drop) = self.file_drops.pop_front() else {
            return Ok(());
        };
        ensure!(
            self.matches_file_drop_generation(Some(drop.generation)),
            "The editor context changed while the file drop was waiting. Drop it again in the current view."
        );
        if let Some(target) = &drop.placement {
            ensure!(
                destination_ready
                    && document == Some(target.document.as_path())
                    && scene == target.scene
                    && revision == target.revision,
                "Placement changed while the file drop was waiting. Drop it again in the current scene."
            );
        }
        self.queue_intake(drop.paths, drop.cooker, drop.placement)
    }
}
