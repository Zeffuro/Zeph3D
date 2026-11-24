use std::{borrow::Cow, path::PathBuf};

use eframe::egui;
use zeph_asset::AssetId;

use super::{
    AssetBrowser, BrowserKind, ImportRequest, MAX_DETAIL, MAX_QUERY, MoveRequest, Outcome,
    index::DependencyState, source,
};

#[derive(Default)]
pub(super) struct ImportForm {
    open: bool,
    source: String,
    id: String,
    cooker: String,
    kind: Option<BrowserKind>,
    mesh_lods: bool,
}

impl AssetBrowser {
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let mut query = Cow::Borrowed(self.query.as_str());
        let mut kind = self.kind;
        let (refresh, toggle_import) = ui
            .horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut query)
                        .hint_text("Search assets")
                        .desired_width(160.0)
                        .char_limit(MAX_QUERY),
                );
                egui::ComboBox::from_id_salt("asset-kind")
                    .selected_text(kind.map_or("All types", BrowserKind::label))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut kind, None, "All types");
                        for asset_type in BrowserKind::ALL {
                            ui.selectable_value(&mut kind, Some(asset_type), asset_type.label());
                        }
                    });
                let refresh = ui
                    .add_enabled(!self.is_busy(), egui::Button::new("Refresh"))
                    .clicked();
                let toggle_import = ui
                    .button(if self.form.open {
                        "Close import"
                    } else {
                        "Import…"
                    })
                    .clicked();
                (refresh, toggle_import)
            })
            .inner;
        let query = match query {
            Cow::Owned(query) => Some(query),
            Cow::Borrowed(query) if self.kind != kind => Some(query.to_owned()),
            Cow::Borrowed(_) => None,
        };
        if refresh && let Err(error) = self.refresh() {
            self.failure(error);
        }
        if toggle_import {
            self.form.open = !self.form.open;
        }
        if let Some(query) = query
            && let Err(error) = self.set_filter(query, kind)
        {
            self.failure(error);
        }
        self.show_job(ui);
        if let Some(warning) = &self.watch_warning {
            ui.label("Automatic refresh unavailable")
                .on_hover_text(warning);
        }
        if self.form.open {
            self.show_import(ui);
        }
        if let Some(number) = self.selected_index() {
            egui::CollapsingHeader::new("Asset details")
                .default_open(true)
                .show(ui, |ui| {
                    self.show_detail(ui, number);
                    self.show_move(ui, number);
                });
        }
        if !self.index.diagnostics.is_empty() || self.index.skipped_diagnostics != 0 {
            ui.collapsing("Scan diagnostics", |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("asset-scan-issues")
                    .max_height(100.0)
                    .show(ui, |ui| {
                        for error in &self.index.diagnostics {
                            ui.label(error);
                        }
                        if self.index.skipped_diagnostics != 0 {
                            ui.label(format!(
                                "{} further diagnostics",
                                self.index.skipped_diagnostics
                            ));
                        }
                    });
            });
        }
        let mut selection = None;
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        egui::ScrollArea::vertical()
            .id_salt("asset-rows")
            .auto_shrink([false, true])
            .show_rows(ui, row_height, self.visible.len(), |ui, visible| {
                #[cfg(test)]
                {
                    self.drawn_rows = visible.len();
                }
                for position in visible {
                    let number = self.visible[position];
                    let file = &self.index.files[number];
                    let problems = self.index.problems[number];
                    let name = file
                        .id
                        .as_ref()
                        .map_or_else(|| file.path.to_string_lossy(), |id| id.as_str().into());
                    let name = if problems == 0 {
                        name.into_owned()
                    } else {
                        format!("{name} · {problems} issues")
                    };
                    let selected = self.selected.as_deref() == Some(file.path.as_path());
                    let response = ui
                        .add(egui::Button::selectable(selected, name).truncate())
                        .on_hover_ui(|ui| {
                            ui.set_max_width(ui.spacing().tooltip_width);
                            ui.label(file.path.display().to_string());
                        });
                    if response.clicked() {
                        selection = Some(file.path.clone());
                    }
                }
            });
        if let Some(selection) = selection
            && let Err(error) = self.select(Some(selection))
        {
            self.failure(error);
        }
    }

    fn show_job(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.weak(match self.query.is_empty() && self.kind.is_none() {
                true => format!("{} assets and sources", self.visible.len()),
                false => format!("{} of {}", self.visible.len(), self.index.files.len()),
            });
            if let Some(job) = &self.job {
                ui.spinner();
                if job.progress.cancelled() {
                    ui.label("Cancelling…");
                } else {
                    ui.label(format!(
                        "{} · {}",
                        job.kind.label(),
                        job.progress.processed()
                    ));
                    if ui.button("Cancel").clicked() {
                        self.cancel();
                    }
                }
            }
        });
        match &self.outcome {
            Outcome::Ready => {}
            Outcome::Imported(id) => {
                ui.label(format!("Imported {id}"));
            }
            Outcome::Moved(id) => {
                ui.label(format!("Moved {id}"));
            }
            Outcome::Cancelled => {
                ui.label("Asset job cancelled");
            }
            Outcome::Failed(message) => {
                ui.colored_label(ui.visuals().error_fg_color, message);
            }
        }
        if let Some(warning) = &self.move_warning {
            ui.colored_label(ui.visuals().warn_fg_color, warning);
        }
    }

    fn show_import(&mut self, ui: &mut egui::Ui) {
        let form = &mut self.form;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("asset-import-kind")
                .selected_text(form.kind.map_or("Import type", BrowserKind::label))
                .show_ui(ui, |ui| {
                    for kind in [
                        BrowserKind::Mesh,
                        BrowserKind::Texture,
                        BrowserKind::Animation,
                        BrowserKind::Environment,
                    ] {
                        ui.selectable_value(&mut form.kind, Some(kind), kind.label());
                    }
                });
            ui.add(
                egui::TextEdit::singleline(&mut form.source)
                    .hint_text("source/file")
                    .desired_width(150.0)
                    .char_limit(122),
            );
            ui.add(
                egui::TextEdit::singleline(&mut form.id)
                    .hint_text("Asset ID")
                    .desired_width(100.0)
                    .char_limit(255),
            );
            ui.add(
                egui::TextEdit::singleline(&mut form.cooker)
                    .hint_text("Cooker path (optional)")
                    .desired_width(150.0)
                    .char_limit(1024),
            );
        });
        if let Some(kind) = form.kind {
            ui.weak(match kind {
                BrowserKind::Mesh => "glTF or GLB",
                BrowserKind::Texture => "KTX2",
                BrowserKind::Animation => "Skinned glTF or GLB, or animation JSON",
                BrowserKind::Environment => "2:1 equirectangular Radiance HDR",
                _ => unreachable!("import form kind"),
            });
            if kind == BrowserKind::Mesh {
                ui.checkbox(&mut form.mesh_lods, "Generate mesh LODs");
            }
        }
        let can_cook = !self.is_busy() && self.form.kind.is_some();
        if ui
            .add_enabled(can_cook, egui::Button::new("Cook new asset"))
            .clicked()
        {
            let result = (|| {
                let id = AssetId::parse(self.form.id.trim())?;
                let cooker = self.form.cooker.trim();
                self.start_import(ImportRequest {
                    kind: self.form.kind.expect("selected import type"),
                    source: self.form.source.trim().into(),
                    id,
                    cooker: (!cooker.is_empty()).then(|| PathBuf::from(cooker)),
                    mesh_lods: self.form.kind == Some(BrowserKind::Mesh) && self.form.mesh_lods,
                })
            })();
            if let Err(error) = result {
                self.failure(error);
            }
        }
    }

    fn show_detail(&mut self, ui: &mut egui::Ui, number: usize) {
        let file = &self.index.files[number];
        ui.label(file.path.display().to_string());
        ui.weak(file.kind.label());
        if let Some(error) = file.error.as_deref().or(self.index.identity_error(number)) {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if file.source
            && file.kind.accepts_import(&file.path)
            && ui.button("Use as import source").clicked()
        {
            self.form.open = true;
            self.form.kind = Some(file.kind);
            self.form.source = file.path.to_string_lossy().replace('\\', "/");
        }
        if file.source
            && source::is_gltf(&file.path)
            && ui.button("Use as animation source").clicked()
        {
            self.form.open = true;
            self.form.kind = Some(BrowserKind::Animation);
            self.form.source = file.path.to_string_lossy().replace('\\', "/");
        }
        if let Some((path, hash)) = self.thumbnail_key() {
            let path = path.to_owned();
            if let Some(entry) = self
                .thumbnails
                .iter_mut()
                .find(|entry| entry.thumbnail.path == path && entry.thumbnail.hash == hash)
            {
                let texture = entry.texture.get_or_insert_with(|| {
                    ui.ctx().load_texture(
                        path.display().to_string(),
                        entry.thumbnail.image.clone(),
                        egui::TextureOptions::LINEAR,
                    )
                });
                ui.image((texture.id(), texture.size_vec2()));
            }
        }
        if !file.dependencies.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("asset-dependencies")
                .max_height(100.0)
                .show(ui, |ui| {
                    for dependency in self.index.detail(number).take(MAX_DETAIL) {
                        let name = dependency.path.as_ref().map_or_else(
                            || dependency.id.as_str().into(),
                            |path| path.display().to_string(),
                        );
                        let description = format!("{} · {}", dependency.state.label(), name);
                        if dependency.state == DependencyState::Current {
                            ui.label(description);
                        } else {
                            ui.colored_label(ui.visuals().warn_fg_color, description);
                        }
                    }
                    if file.dependencies.len() > MAX_DETAIL {
                        ui.weak(format!(
                            "{} more dependencies",
                            file.dependencies.len() - MAX_DETAIL
                        ));
                    }
                });
        }
    }

    fn show_move(&mut self, ui: &mut egui::Ui, number: usize) {
        let file = &self.index.files[number];
        let Some(id) = file.id.as_ref().filter(|_| self.index.movable(number)) else {
            return;
        };
        let enabled = !self.is_busy();
        if let Some((selected, path)) = self
            .move_form
            .as_mut()
            .filter(|(selected, _)| selected == id)
        {
            ui.label("Destination under assets/");
            ui.add(egui::TextEdit::singleline(path).char_limit(1024));
            let (submit, cancel) = ui
                .horizontal(|ui| {
                    (
                        ui.add_enabled(enabled, egui::Button::new("Move asset"))
                            .clicked(),
                        ui.button("Cancel").clicked(),
                    )
                })
                .inner;
            if submit {
                let request = MoveRequest {
                    id: selected.clone(),
                    destination: PathBuf::from(path.trim()),
                };
                match self.start_move(request) {
                    Ok(()) => self.move_form = None,
                    Err(error) => self.failure(error),
                }
            } else if cancel {
                self.move_form = None;
            }
        } else if ui
            .add_enabled(enabled, egui::Button::new("Move or rename…"))
            .clicked()
        {
            self.move_form = Some((id.clone(), file.path.to_string_lossy().replace('\\', "/")));
        }
    }
}
