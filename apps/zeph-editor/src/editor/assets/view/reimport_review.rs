use eframe::egui;

use crate::editor::assets::{AssetBrowser, reimport::SourceReview};

pub(in crate::editor::assets) struct ReimportReview {
    review: SourceReview,
    selected: usize,
}

impl ReimportReview {
    pub(in crate::editor::assets) fn new(review: SourceReview) -> Self {
        Self {
            review,
            selected: 0,
        }
    }

    fn contents(&mut self, ui: &mut egui::Ui, busy: bool) -> (bool, bool) {
        ui.heading("Review source changes");
        self.review.show_invalid_sources(ui);
        let plan = &self.review.plan;
        if plan.is_empty() {
            if self.review.invalid_sources.is_empty() {
                ui.label("No changed sources with cooked dependents.");
            }
            return (false, ui.button("Close").clicked());
        }

        let assets = plan.assets.len();
        let sources = plan.source_count;
        let source_label = if sources == 1 { "source" } else { "sources" };
        let asset_label = if assets == 1 { "asset" } else { "assets" };
        ui.label(format!(
            "{assets} {asset_label} to reimport from {sources} changed {source_label}."
        ));
        ui.separator();
        let row_height = ui.spacing().interact_size.y;
        let list_height = (ui.ctx().content_rect().height() * 0.22).clamp(44.0, 180.0);
        egui::ScrollArea::vertical()
            .id_salt("reimport-assets")
            .max_height(list_height)
            .show_rows(ui, row_height, assets, |ui, rows| {
                for index in rows {
                    let asset = &plan.assets[index];
                    if ui
                        .selectable_label(self.selected == index, asset.id.as_str())
                        .on_hover_text(asset.path.display().to_string())
                        .clicked()
                    {
                        self.selected = index;
                    }
                }
            });
        ui.separator();
        ui.strong("Changed inputs");
        egui::ScrollArea::vertical()
            .id_salt(("reimport-sources", self.selected))
            .max_height(92.0)
            .show(ui, |ui| {
                for source in &plan.assets[self.selected].sources {
                    ui.label(source.to_string_lossy());
                }
            });
        ui.horizontal(|ui| {
            let reimport = ui
                .add_enabled(
                    !busy,
                    egui::Button::new(format!("Reimport {assets} {asset_label}")),
                )
                .clicked();
            (reimport, ui.button("Cancel").clicked())
        })
        .inner
    }
}

impl SourceReview {
    pub(in crate::editor::assets) fn show_invalid_sources(&self, ui: &mut egui::Ui) {
        if self.invalid_sources.is_empty() {
            return;
        }
        ui.strong("Source files to fix");
        let row_height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("invalid-source-files")
            .max_height(100.0)
            .show_rows(ui, row_height, self.invalid_sources.len(), |ui, rows| {
                for (path, error) in &self.invalid_sources[rows] {
                    let text = format!("{} — {error}", path.display());
                    ui.add(egui::Label::new(&text).truncate())
                        .on_hover_text(text);
                }
            });
        ui.weak("Correct the source file, then review changes again.");
    }
}

impl AssetBrowser {
    pub(super) fn show_reimport_review(&mut self, ctx: &egui::Context) {
        let Some(mut review) = self.reimport_review.take() else {
            return;
        };
        let response = egui::Modal::new(egui::Id::new("reimport-review")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 32.0).clamp(200.0, 500.0));
            review.contents(ui, self.is_busy())
        });
        let (apply, cancel) = response.inner;
        if apply {
            if let Err(error) = self.start_reimport_changed(review.review.plan) {
                self.failure(error);
            }
        } else if !cancel && !response.should_close() {
            self.reimport_review = Some(review);
        }
    }
}
