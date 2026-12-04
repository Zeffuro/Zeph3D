use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::{Editor, ModelPlacementNotice, draw_placement};
use crate::editor::assets::{
    ImportDestination, ImportPlacement, PlacementIntake, file_drop_target, is_model_source,
};

impl Editor {
    pub(in crate::editor::viewport) fn interact_model_file_drop(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> Result<bool> {
        let Some(target) = file_drop_target(ui, response.interact_rect) else {
            return Ok(false);
        };
        if self
            .camera_monitor_bounds(response.interact_rect)
            .is_some_and(|monitor| monitor.contains(target.point))
        {
            return Ok(true);
        }
        if !target.released {
            let model = ui.input(|input| match input.raw.hovered_files.as_slice() {
                [file] => file.path.as_deref().is_none_or(is_model_source),
                _ => false,
            });
            let label = if self.assets.is_busy() && target.wayland_generation.is_none() {
                "Wait for the current asset job"
            } else if let Some(reason) = self.model_placement_disabled() {
                reason
            } else if !model {
                "Drop one glTF or GLB model"
            } else if self.assets.is_busy() {
                "Release to queue model placement"
            } else {
                "Release to import and place"
            };
            draw_placement(ui, response.rect, target.point, label);
            return Ok(true);
        }
        let [path]: [PathBuf; 1] = target
            .take_paths(ui.ctx())
            .try_into()
            .map_err(|_| anyhow::anyhow!("Drop one glTF or GLB model in the viewport"))?;
        ensure!(
            is_model_source(&path),
            "Drop one glTF or GLB model in the viewport"
        );
        if let Some(reason) = self.model_placement_disabled() {
            anyhow::bail!("{reason}");
        }
        let document = self
            .document
            .as_ref()
            .context("Open a project to import a model")?
            .path()
            .to_owned();
        let (point, _) = self
            .asset_drop_position(response.rect, target.point)
            .context("No placement point under the cursor")?;
        self.assets.submit_placement_file_drop(
            path,
            ImportPlacement {
                document,
                scene: self.selected.clone(),
                revision: self.session.revision(),
                wayland_generation: target.wayland_generation,
                destination: ImportDestination::Model {
                    point: point.position,
                    on_ground: point.on_ground,
                },
            },
        )?;
        self.error = None;
        self.status = "Importing model for viewport placement".into();
        self.viewport_tools.model_placement_notice = None;
        ui.ctx().request_repaint();
        Ok(true)
    }

    pub(in crate::editor::viewport) fn draw_model_import_status(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
    ) {
        if self.assets.placing_import() {
            Self::draw_placement_import_status(ui, rect, "Importing model…");
        } else if let Some(notice) = self.viewport_tools.model_placement_notice.as_ref()
            && self.error.is_none()
            && !self.play.active()
            && notice.message == self.status
            && let Some(remaining) = notice.until.checked_duration_since(Instant::now())
        {
            Self::draw_placement_import_status(ui, rect, &notice.message);
            ui.ctx().request_repaint_after(remaining);
        }
    }

    pub(in crate::editor) fn draw_placement_import_status(
        ui: &egui::Ui,
        rect: egui::Rect,
        label: &str,
    ) {
        let painter = ui.painter().with_clip_rect(rect);
        let padding = egui::vec2(8.0, 4.0);
        let text = painter.layout(
            label.into(),
            egui::TextStyle::Body.resolve(ui.style()),
            ui.visuals().text_color(),
            (rect.width() - 2.0 * (padding.x + 8.0)).max(1.0),
        );
        let background = egui::Rect::from_min_size(
            rect.left_bottom() + egui::vec2(8.0, -8.0 - text.size().y - padding.y * 2.0),
            text.size() + padding * 2.0,
        );
        painter.rect_filled(background, 4.0, ui.visuals().panel_fill);
        painter.galley(background.min + padding, text, ui.visuals().text_color());
    }

    pub(in crate::editor) fn poll_assets(&mut self) -> bool {
        self.assets.poll_with_session(&mut self.session);
        self.finish_script_file_drop();
        self.poll_cooked_refresh();
        self.finish_clip_binding();
        let mut revealed_image = false;
        match self.assets.take_imported_placement() {
            Some(Ok((placement, intake))) => {
                let before = placement.revision;
                match self.finish_imported_drop(placement, &intake) {
                    Ok(image) => {
                        revealed_image = image;
                        if let Some(document) = &self.document {
                            self.assets.advance_queued_drop_revision(
                                document.path(),
                                &self.selected,
                                before,
                                self.session.revision(),
                            );
                        }
                    }
                    Err(error) => {
                        self.error = Some(format!(
                            "{} is in Assets. Placement failed. {error:#}",
                            intake.asset.id
                        ));
                    }
                }
            }
            Some(Err(error)) => self.error = Some(format!("Import and place: {error}")),
            None => {}
        }
        let destination_ready =
            self.assets
                .next_queued_placement()
                .is_none_or(|target| match &target.destination {
                    ImportDestination::Model { .. } => self.can_place_asset(),
                    ImportDestination::UiImage {
                        document, layer, ..
                    } => self.can_finish_canvas_image_drop(document, *layer),
                });
        if let Err(error) = self.assets.start_queued_file_drop(
            self.document.as_ref().map(|document| document.path()),
            &self.selected,
            self.session.revision(),
            destination_ready,
        ) {
            self.error = Some(format!("File drop: {error:#}"));
        }
        revealed_image
    }

    pub(in crate::editor) fn finish_imported_drop(
        &mut self,
        target: ImportPlacement,
        intake: &PlacementIntake,
    ) -> Result<bool> {
        let asset = &intake.asset;
        let model = matches!(&target.destination, ImportDestination::Model { .. });
        let context_changed = if model {
            "The placement context changed. Drag the model from Assets to place it."
        } else {
            "The placement context changed. Drag the texture from Assets onto the UI canvas."
        };
        ensure!(
            self.document.as_ref().is_some_and(
                |doc| doc.path() == target.document && doc.root() == asset.project_root
            ) && self.selected == target.scene
                && self.session.revision() == target.revision
                && self
                    .assets
                    .matches_file_drop_generation(target.wayland_generation),
            context_changed
        );
        match target.destination {
            ImportDestination::Model { point, on_ground } => {
                ensure!(self.can_place_asset(), context_changed);
                let placed = self.place_asset(asset, point, on_ground)?;
                self.status = format!(
                    "{} asset {}. Placed entity \"{}\" ({}) in the Hierarchy.",
                    intake.disposition.label(),
                    asset.id,
                    placed.name,
                    placed.id,
                );
                self.viewport_tools.model_placement_notice = Some(ModelPlacementNotice {
                    message: self.status.clone(),
                    until: Instant::now() + Duration::from_secs(5),
                });
                Ok(false)
            }
            ImportDestination::UiImage {
                document,
                layer,
                layout,
            } => {
                ensure!(
                    self.can_finish_canvas_image_drop(&document, layer),
                    context_changed
                );
                self.add_canvas_image(document, layer, layout, asset.id.clone())?;
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use zeph_asset::AssetId;
    use zeph_render::editing::EditCommand;

    use super::*;
    use crate::editor::{
        assets::{BrowserKind, DraggedAsset, IntakeDisposition},
        document::Document,
        scene_entities,
    };

    #[test]
    fn model_drop_uses_captured_point_and_rejects_stale_scene_edits() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let manifest = root.join("project.json");
        fs::write(
            &manifest,
            br#"{
            "version":1,"title":"Model placement","default_scene":"main",
            "scenes":[
                {"id":"main","title":"Main","background":[0,0,0],
                 "geometry":{"type":"entities","entities":[],"terrain":{
                   "origin":[0,0,0],"width":2,"depth":2,"cell_size":2,
                   "heights":[0,0,0,0],"low_color":[0,0,0],"high_color":[1,1,1]}}},
                {"id":"other","title":"Other","background":[0,0,0],
                 "geometry":{"type":"entities","entities":[]}}
            ]
        }"#,
        )?;
        let id = AssetId::parse("mesh/beacon")?;
        let asset = Path::new("assets").join(id.relative_path());
        fs::create_dir_all(root.join(asset.parent().unwrap()))?;
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../projects/showcase")
                .join(&asset),
            root.join(&asset),
        )?;
        let (document, session) = Document::load(&manifest)?;
        let document_path = document.path().to_owned();
        let mut model = PlacementIntake {
            asset: DraggedAsset {
                id,
                kind: BrowserKind::Mesh,
                project_root: document.root().to_owned(),
            },
            disposition: IntakeDisposition::Imported,
        };
        let mut editor = Editor::new(&egui::Context::default(), None, document, session, root);
        let revision = editor.session.revision();
        let point = [3.0, 1.0, -4.0];
        let target = |revision| ImportPlacement {
            document: document_path.clone(),
            scene: "main".into(),
            revision,
            wayland_generation: None,
            destination: ImportDestination::Model {
                point,
                on_ground: false,
            },
        };
        editor.select("other".into());
        assert!(
            editor
                .finish_imported_drop(target(revision), &model)
                .is_err()
        );
        assert!(!editor.session.can_undo());
        editor.select("main".into());
        editor.terrain_tools.enabled = true;
        for mode in [
            crate::editor::terrain::BrushMode::Paint,
            crate::editor::terrain::BrushMode::Sculpt,
        ] {
            editor.terrain_tools.mode = mode;
            assert!(editor.model_placement_disabled().is_none());
        }
        assert!(!editor.finish_imported_drop(target(revision), &model)?);
        let [entity] = scene_entities(&editor.session, "main")
            .unwrap()
            .entities
            .as_slice()
        else {
            anyhow::bail!("Expected a single placed entity");
        };
        assert_eq!(entity.transform.translation, point);
        assert!(editor.terrain_tools.enabled);
        assert_eq!(editor.entities.selected(), Some(entity.id.as_str()));
        assert_eq!(
            editor.status,
            "Imported asset mesh/beacon. Placed entity \"beacon\" (beacon) in the Hierarchy."
        );
        assert_eq!(
            editor
                .viewport_tools
                .model_placement_notice
                .as_ref()
                .unwrap()
                .message,
            editor.status
        );
        assert!(
            editor
                .finish_imported_drop(target(revision), &model)
                .is_err()
        );
        model.disposition = IntakeDisposition::Reused;
        editor.terrain_tools.mode = crate::editor::terrain::BrushMode::Paint;
        editor.finish_imported_drop(target(editor.session.revision()), &model)?;
        assert_eq!(editor.entities.selected(), Some("beacon-2"));
        assert_eq!(
            editor.status,
            "Reused asset mesh/beacon. Placed entity \"beacon\" (beacon-2) in the Hierarchy."
        );
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(
            scene_entities(&editor.session, "main")
                .unwrap()
                .entities
                .len(),
            1
        );
        editor.apply_edit(EditCommand::Undo {})?;
        assert!(
            scene_entities(&editor.session, "main")
                .unwrap()
                .entities
                .is_empty()
        );
        assert!(!editor.session.can_undo());
        assert!(root.join(asset).is_file());
        Ok(())
    }
}
