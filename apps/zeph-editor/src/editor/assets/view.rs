use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use eframe::egui;
use zeph_asset::AssetId;

use super::{
    AssetBrowser, BrowserKind, ImportRequest, MAX_DETAIL, MAX_QUERY, MoveRequest, Outcome,
    index::{DependencyState, IndexedFile},
    row_actions::SceneCreation,
    source, thumbnail_texture,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Layout {
    List,
    Grid,
    Files,
}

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
    #[cfg(test)]
    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.show_with_scene_creation(ui, true);
    }

    pub fn show_with_scene_creation(&mut self, ui: &mut egui::Ui, editable: bool) -> bool {
        #[cfg(test)]
        {
            self.drawn_rows = 0;
        }
        let can_refresh = !self.is_busy();
        let prior_layout = self.layout;
        if self.layout != Layout::Files {
            self.show_filter(ui);
        }
        let (refresh, toggle_import, toggle_details) = ui
            .horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.layout, Layout::List, "List");
                ui.selectable_value(&mut self.layout, Layout::Grid, "Grid");
                ui.selectable_value(&mut self.layout, Layout::Files, "Files");
                let refresh = ui
                    .add_enabled(can_refresh, egui::Button::new("Refresh"))
                    .clicked();
                let toggle_import = ui
                    .button(if self.form.open {
                        "Close import"
                    } else {
                        "Import…"
                    })
                    .clicked();
                let toggle_details = ui
                    .add_enabled(
                        self.detail_index().is_some()
                            || (self.layout == Layout::Files && self.files.file.is_some()),
                        egui::Button::selectable(self.details_open, "Details"),
                    )
                    .clicked();
                (refresh, toggle_import, toggle_details)
            })
            .inner;
        if self.layout != prior_layout {
            self.details_open = false;
            ui.ctx().request_repaint();
            if self.layout == Layout::Files {
                self.reload_folder();
            }
        }
        if refresh && let Err(error) = self.refresh() {
            self.failure(error);
            if self.layout == Layout::Files {
                self.reload_folder();
            }
        }
        if toggle_import {
            self.form.open = !self.form.open;
        }
        if toggle_details {
            self.details_open = !self.details_open;
        }
        self.show_job(ui);
        if let Some(warning) = &self.watch_warning {
            ui.label("Automatic refresh unavailable")
                .on_hover_text(warning);
        }
        if self.form.open {
            self.show_import(ui);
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
        let mut create = SceneCreation {
            editable,
            requested: None,
        };
        let selection = match self.layout {
            Layout::List => self.show_list(ui, &mut create),
            Layout::Grid => self.show_grid(ui, &mut create),
            Layout::Files => {
                self.show_files(ui, &mut create);
                None
            }
        };
        if let Some((number, details)) = selection {
            let path = self.index.files[number].path.clone();
            if let Err(error) = self.select(Some(path)) {
                self.failure(error);
            }
            self.details_open |= details;
        }
        self.show_details_window(ui, &mut create);
        if let Some(number) = create.requested {
            let path = self.index.files[number].path.clone();
            match self.select(Some(path)) {
                Ok(()) => {
                    self.files.file = None;
                    return true;
                }
                Err(error) => self.failure(error),
            }
        }
        false
    }

    fn show_filter(&mut self, ui: &mut egui::Ui) {
        let mut query = Cow::Borrowed(self.query.as_str());
        let mut kind = self.kind;
        ui.horizontal_wrapped(|ui| {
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
        });
        let query = match query {
            Cow::Owned(query) => Some(query),
            Cow::Borrowed(query) if self.kind != kind => Some(query.to_owned()),
            Cow::Borrowed(_) => None,
        };
        if let Some(query) = query
            && let Err(error) = self.set_filter(query, kind)
        {
            self.failure(error);
        }
    }

    fn show_list(
        &mut self,
        ui: &mut egui::Ui,
        create: &mut SceneCreation,
    ) -> Option<(usize, bool)> {
        let mut selection = None;
        let height = row_height(ui);
        egui::ScrollArea::vertical()
            .id_salt("asset-rows")
            .auto_shrink([false, true])
            .show_rows(ui, height, self.displayed().len(), |ui, visible| {
                #[cfg(test)]
                {
                    self.drawn_rows = visible.len();
                }
                for position in visible {
                    let number = self.displayed()[position];
                    let file = &self.index.files[number];
                    let name = asset_name(file);
                    let kind =
                        asset_type_label(file.kind, file.source, self.index.problems[number]);
                    let selected = self.selected.as_deref() == Some(file.path.as_path());
                    let response = ui
                        .push_id(("asset-list", &self.root, &file.path), |ui| {
                            row(ui, height, selected, &name, &kind, self.asset_sense(number))
                        })
                        .inner;
                    let response = self.asset_response(response, number, create);
                    if response.clicked() || response.double_clicked() {
                        selection = Some((number, response.double_clicked()));
                    }
                }
            });
        selection
    }

    fn detail_index(&self) -> Option<usize> {
        self.selected_index().filter(|&number| {
            self.layout != Layout::Files
                || self.index.files[number].path.parent() == Some(self.files.path.as_path())
        })
    }

    fn show_details_window(&mut self, ui: &mut egui::Ui, create: &mut SceneCreation) {
        if !self.details_open {
            return;
        }
        let asset = self.detail_index();
        let file = (self.layout == Layout::Files)
            .then_some(self.files.file.as_deref())
            .flatten();
        if asset.is_none() && file.is_none() {
            self.details_open = false;
            return;
        }
        let file = file.map(Path::to_owned);
        let panel = ui.max_rect();
        let viewport = ui.ctx().content_rect();
        let width = (viewport.width() - 16.0).clamp(0.0, 340.0);
        let x = if viewport.right() - panel.right() >= panel.left() - viewport.left() {
            panel.right() + 8.0
        } else {
            panel.left() - width - 8.0
        };
        let position = egui::pos2(x, panel.top());
        let mut open = true;
        egui::Window::new("Asset details")
            .id(ui.make_persistent_id("asset-details"))
            .open(&mut open)
            .default_pos(position)
            .default_width(width)
            .default_height(220.0)
            .max_height(380.0)
            .vscroll(true)
            .show(ui.ctx(), |ui| {
                if let Some(number) = asset {
                    self.show_detail(ui, number, create);
                    self.show_move(ui, number);
                    if self.index.files[number].source
                        && ui
                            .add_enabled(
                                !self.is_busy(),
                                egui::Button::new("Reimport changed dependents"),
                            )
                            .clicked()
                    {
                        let source = super::source::portable_path(&self.index.files[number].path);
                        let cooker = self.form.cooker.trim();
                        let cooker = (!cooker.is_empty()).then(|| PathBuf::from(cooker));
                        if let Err(error) = source.and_then(|source| {
                            self.start_reimport(super::ReimportRequest { source, cooker })
                        }) {
                            self.failure(error);
                        }
                    }
                } else if let Some(path) = &file {
                    ui.label(path_label(path));
                    ui.weak(super::files::file_type_label(path));
                }
            });
        self.details_open = open;
    }

    fn show_folder(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        ui.menu_button("Folder", |ui| {
            for (folder, label) in [
                ("", "All folders"),
                ("assets", "assets/"),
                ("source", "source/"),
            ] {
                if ui.selectable_label(self.folder == folder, label).clicked() {
                    self.folder = folder.to_owned();
                    changed = true;
                    ui.close();
                }
            }
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut self.folder)
                        .hint_text("Project folder path")
                        .desired_width(160.0)
                        .char_limit(MAX_QUERY),
                )
                .changed();
        });
        if changed {
            self.rebuild_folder();
        }
        if !self.folder.trim().is_empty() {
            ui.add(egui::Label::new(self.folder.trim()).truncate());
        }
    }

    fn show_job(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if self.layout != Layout::Files {
                self.show_folder(ui);
                ui.weak(
                    match self.query.is_empty()
                        && self.kind.is_none()
                        && self.folder.trim().is_empty()
                    {
                        true => format!("{} assets and sources", self.visible.len()),
                        false => {
                            format!("{} of {}", self.displayed().len(), self.index.files.len())
                        }
                    },
                );
            }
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
            Outcome::Reimported(report) => {
                ui.label(format!(
                    "Reimported {} assets. Reopen the project to load the new versions.",
                    report.assets.len()
                ));
                if let Some(path) = &report.retained_backup {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("Previous assets retained in {}", path.display()),
                    );
                }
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

    fn show_detail(&mut self, ui: &mut egui::Ui, number: usize, create: &mut SceneCreation) {
        let file = &self.index.files[number];
        ui.label(path_label(&file.path));
        ui.weak(file.kind.label());
        if let Some(id) = &file.id {
            ui.monospace(id.as_str());
        }
        if self.animation_at(number).is_some() {
            create.button(ui, number);
        }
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
            if let Some(image) = thumbnail_texture(ui, &mut self.thumbnails, &path, hash) {
                ui.image(image);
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
                            |path| path_label(path).into_owned(),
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

pub(super) fn path_label(path: &Path) -> Cow<'_, str> {
    let path = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '\\' {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        path
    }
}

pub(super) fn asset_name(file: &IndexedFile) -> Cow<'_, str> {
    if let Some(id) = &file.id {
        Cow::Borrowed(id.as_str().rsplit('/').next().unwrap_or(id.as_str()))
    } else {
        file.path
            .file_name()
            .unwrap_or(file.path.as_os_str())
            .to_string_lossy()
    }
}

pub(super) fn asset_type_label(
    kind: BrowserKind,
    source: bool,
    problems: usize,
) -> Cow<'static, str> {
    let label = kind.label();
    let source = if source && kind != BrowserKind::Source {
        " source"
    } else {
        ""
    };
    if problems != 0 {
        Cow::Owned(format!("{label}{source} · {problems} issues"))
    } else if !source.is_empty() {
        Cow::Owned(format!("{label}{source}"))
    } else {
        Cow::Borrowed(label)
    }
}

pub(super) fn row_height(ui: &egui::Ui) -> f32 {
    ui.text_style_height(&egui::TextStyle::Body) + 4.0
}

pub(super) fn row(
    ui: &mut egui::Ui,
    height: f32,
    selected: bool,
    name: &str,
    kind: &str,
    sense: egui::Sense,
) -> egui::Response {
    ui.horizontal(|ui| {
        let width = ui.available_width();
        let kind_width = (width * 0.38).min(130.0);
        let name_width = (width - kind_width - ui.spacing().item_spacing.x).max(0.0);
        let name = ui.add_sized(
            [name_width, height],
            egui::Button::selectable(selected, (name, egui::Atom::grow()))
                .truncate()
                .sense(sense),
        );
        ui.add_sized(
            [kind_width, height],
            egui::Label::new(egui::RichText::new(kind).weak()).truncate(),
        );
        name
    })
    .inner
}
