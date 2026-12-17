use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};

use super::{
    AssetBrowser, ImportPlacement,
    intake::{MAX_DROPPED_FILES, Options, is_model_source},
};

const MAX_PENDING_DROPS: usize = 16;

pub(super) struct QueuedFileDrop {
    paths: Vec<PathBuf>,
    options: Options,
    placement: Option<ImportPlacement>,
    generation: u64,
}

impl AssetBrowser {
    pub(in crate::editor) fn submit_intake_file_drop(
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
            options: self.intake_options(cooker),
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
            options: self.intake_options(self.form.cooker_path()),
            placement: Some(placement),
            generation,
        })
    }

    fn defer_file_drop(&mut self, drop: QueuedFileDrop) -> Result<()> {
        ensure!(
            self.file_drops.len() < MAX_PENDING_DROPS,
            "The file drop queue is full"
        );
        if drop.paths.iter().any(|path| is_model_source(path)) {
            self.form.texture_encoding = None;
        }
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
        self.start_intake_with_options(drop.paths, drop.options, drop.placement)
    }
}

#[cfg(test)]
#[test]
fn queued_drops_capture_their_own_texture_options() -> Result<()> {
    use super::{tests::asset_fixture, texture_policy::Encoding};

    let (_fixture, root) = asset_fixture()?;
    let mut browser = AssetBrowser::new(root.path());
    browser.ask_mesh_textures = true;
    browser.form.texture_encoding = Some(Encoding::Balanced);
    browser.submit_intake_file_drop(vec![root.path().join("first.glb")], None, Some(7))?;
    assert_eq!(browser.form.texture_encoding, None);
    browser.ask_mesh_textures = false;
    browser.submit_intake_file_drop(vec![root.path().join("second.gltf")], None, Some(7))?;
    browser.form.texture_encoding = Some(Encoding::Rgba8);
    let first = &browser.file_drops[0].options;
    assert_eq!(first.texture_encoding, Some(Encoding::Balanced));
    assert!(first.ask);
    let second = &browser.file_drops[1].options;
    assert_eq!(second.texture_encoding, None);
    assert!(!second.ask);
    Ok(())
}
