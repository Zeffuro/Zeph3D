use std::path::Path;

use anyhow::Result;
use eframe::egui;
use zeph_asset::AssetId;

use super::{AssetBrowser, Outcome, reimport, watch::Changes};

#[derive(Default)]
pub(super) struct Review {
    scan: Option<(u64, reimport::SourceReview)>,
    selected: Option<AssetId>,
}

impl AssetBrowser {
    pub(in crate::editor) fn scan_asset_review_sources(&mut self) -> Result<()> {
        self.refresh_with_changes(Changes::source(Path::new("source")))
    }

    pub(in crate::editor) fn draw_asset_review_sources(&mut self, ui: &mut egui::Ui) -> bool {
        if let Outcome::Failed(error) = &self.outcome {
            ui.label(error);
        }
        let busy = self.is_busy();
        if busy {
            ui.weak("Scanning project assets…");
            if self.scan_generation == 0 {
                return false;
            }
        }
        let review = &mut self.source_review_tool;
        if review.scan.as_ref().map(|(generation, _)| *generation) != Some(self.scan_generation) {
            review.scan = Some((self.scan_generation, reimport::review_sources(&self.index)));
        }
        let (_, sources) = review.scan.as_ref().unwrap();
        sources.show_invalid_sources(ui);
        let plan = &sources.plan;
        if plan.is_empty() {
            review.selected = None;
            if sources.invalid_sources.is_empty() {
                ui.label("No changed sources with cooked dependents.");
            }
            return false;
        }
        let mut selected = review
            .selected
            .as_ref()
            .and_then(|id| plan.assets.binary_search_by(|row| row.id.cmp(id)).ok())
            .unwrap_or(0);
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("affected-assets")
            .max_height(180.0)
            .show_rows(ui, height, plan.assets.len(), |ui, rows| {
                for index in rows {
                    let asset = &plan.assets[index];
                    if ui
                        .add(
                            egui::Button::selectable(index == selected, asset.id.as_str())
                                .truncate(),
                        )
                        .on_hover_text(asset.id.as_str())
                        .clicked()
                    {
                        selected = index;
                    }
                }
            });
        let asset = &plan.assets[selected];
        if review.selected.as_ref() != Some(&asset.id) {
            review.selected = Some(asset.id.clone());
        }
        ui.separator();
        ui.strong("Changed inputs");
        for source in &asset.sources {
            ui.label(source.to_string_lossy());
        }
        let row = asset
            .has_unique_identity()
            .then(|| self.index.cooked_row(&asset.id))
            .flatten();
        let reveal = ui.add_enabled(!busy && row.is_some(), egui::Button::new("Show in Assets"));
        if busy {
            reveal.on_disabled_hover_text("Wait for the current asset job to finish.");
            return false;
        }
        if row.is_none() {
            reveal.on_disabled_hover_text("The cooked asset could not be identified uniquely.");
            return false;
        }
        if let Some(row) = row.filter(|_| reveal.clicked()) {
            let path = self.index.files[row].path.clone();
            match self.reveal_search_asset(path) {
                Ok(()) => {
                    self.details_open = true;
                    return true;
                }
                Err(error) => self.failure(error),
            }
        }
        false
    }
}
