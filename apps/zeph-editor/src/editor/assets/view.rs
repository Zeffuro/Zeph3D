use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

use eframe::egui;
use zeph_asset::AssetId;

use super::{
    AssetBrowser, AssetSceneAction, BrowserKind, ImportRequest, MAX_QUERY, MoveRequest, Outcome,
    PreviewRefresh,
    browse::Area,
    index::{DependencyState, IndexedFile},
    reimport::SourceReimportActions,
    row_actions::SceneCreation,
    source, texture_policy, thumbnail_texture,
};

mod dependencies;
mod reimport_review;
#[cfg(test)]
mod tests;
pub(super) use reimport_review::ReimportReview;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Layout {
    List,
    Grid,
}

#[derive(Default)]
pub(super) struct ImportForm {
    open: bool,
    source: String,
    id: String,
    suggested_id: Option<AssetId>,
    cooker: String,
    kind: Option<BrowserKind>,
    mesh_lods: bool,
    pub(super) texture_encoding: Option<texture_policy::Encoding>,
}

impl ImportForm {
    pub fn cooker_path(&self) -> Option<PathBuf> {
        let cooker = self.cooker.trim();
        (!cooker.is_empty()).then(|| PathBuf::from(cooker))
    }

    fn use_source(&mut self, path: &Path, kind: BrowserKind) {
        self.open = true;
        self.kind = Some(kind);
        self.source = path_label(path).into_owned();
        self.suggest_id();
    }

    fn suggest_id(&mut self) {
        if !self.id.is_empty()
            && self
                .suggested_id
                .as_ref()
                .is_none_or(|id| id.as_str() != self.id)
        {
            return;
        }
        let path = Path::new(self.source.trim());
        if let Some(kind) = self.kind.filter(|kind| kind.accepts_import(path))
            && let Ok(id) = source::suggest_asset_id(path, kind)
        {
            self.id = id.as_str().to_owned();
            self.suggested_id = Some(id);
        }
    }
}

impl AssetBrowser {
    pub(in crate::editor) fn shaders(&self) -> &std::sync::Arc<[AssetId]> {
        &self.index.shaders
    }

    pub(in crate::editor) fn selected_shader(&self) -> Option<&AssetId> {
        let file = &self.index.files[self.detail_index()?];
        (file.kind == BrowserKind::Shader).then_some(file.id.as_ref()?)
    }

    #[cfg(test)]
    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.show_with_scene_creation(ui, true, true, None, true);
    }

    pub fn show_with_scene_creation(
        &mut self,
        ui: &mut egui::Ui,
        editable: bool,
        can_place: bool,
        sprite_placement_disabled: Option<&'static str>,
        show_thumbnails: bool,
    ) -> Option<AssetSceneAction> {
        self.repaint_thumbnails(ui.ctx(), false);
        self.show_file_drop(ui);
        #[cfg(test)]
        {
            self.drawn_rows = 0;
        }
        let can_refresh = !self.is_busy();
        self.show_areas(ui);
        if self.area != Area::Files {
            self.show_filter(ui);
        }
        let mut create = SceneCreation {
            editable,
            can_place,
            sprite_placement_disabled,
            requested: None,
        };
        let toggle_import = ui
            .horizontal_wrapped(|ui| {
                #[cfg(windows)]
                if ui
                    .add_enabled(can_refresh, egui::Button::new("Import files…"))
                    .on_hover_text("Copy files from disk into this project and import them")
                    .clicked()
                {
                    let result = crate::platform::browse_asset_intake().and_then(|paths| {
                        paths.map_or(Ok(()), |paths| {
                            self.start_intake(paths, self.form.cooker_path())
                        })
                    });
                    if let Err(error) = result {
                        self.failure(error);
                    }
                }
                ui.add(egui::Button::selectable(self.form.open, "Import options"))
                    .on_hover_text("Cook a managed source with a custom asset ID, type, or options")
                    .clicked()
            })
            .inner;
        let (refresh, toggle_details) = ui
            .horizontal_wrapped(|ui| {
                if self.area == Area::Assets {
                    ui.selectable_value(&mut self.layout, Layout::List, "List");
                    ui.selectable_value(&mut self.layout, Layout::Grid, "Grid");
                }
                let refresh = ui
                    .add_enabled(can_refresh, egui::Button::new("Refresh"))
                    .clicked();
                if self.area == Area::Sources
                    && ui
                        .add_enabled(can_refresh, egui::Button::new("Review changes…"))
                        .on_hover_text(
                            "Review the cooked assets affected by changed project sources",
                        )
                        .clicked()
                    && let Err(error) = self.start_reimport_review()
                {
                    self.failure(error);
                }
                let toggle_details = ui
                    .add_enabled(
                        self.detail_index().is_some()
                            || (self.area == Area::Files && self.files.file.is_some()),
                        egui::Button::selectable(self.details_open, "Details"),
                    )
                    .clicked();
                (refresh, toggle_details)
            })
            .inner;
        if refresh && let Err(error) = self.refresh() {
            self.failure(error);
            if self.area == Area::Files {
                self.reload_folder();
            }
        }
        if toggle_import {
            self.form.open = !self.form.open;
            if !self.form.open {
                self.form.texture_encoding = None;
            }
        }
        if toggle_details {
            self.details_open = !self.details_open;
        }
        self.show_job(ui);
        self.show_selection_actions(ui, &mut create);
        if let Some(warning) = &self.watch_warning {
            ui.label("Automatic refresh unavailable")
                .on_hover_text(warning);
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
        if self.area != Area::Files && self.displayed().is_empty() && !self.is_busy() {
            let scoped = !self.query.trim().is_empty() || !self.folder.trim().is_empty();
            let empty_textures =
                !scoped && self.kind == Some(BrowserKind::Texture) && self.textures().is_empty();
            ui.weak(match (self.area, scoped || self.kind.is_some()) {
                (Area::Assets, _) if empty_textures || self.index.files.is_empty() => {
                    "Drop files here to import assets"
                }
                (_, true) => "No matches for these filters",
                (Area::Assets, false) => "Drop files here to import assets",
                (Area::Sources, false) => "Imported source files appear here",
                (Area::Files, false) => unreachable!(),
            });
        }
        let selection = match (self.area, self.layout) {
            (Area::Assets, Layout::Grid) => self.show_grid(ui, show_thumbnails, &mut create),
            (Area::Assets | Area::Sources, _) => self.show_list(ui, &mut create),
            (Area::Files, _) => {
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
        self.show_import_window(ui.ctx());
        self.show_reimport_review(ui.ctx());
        if let Some((number, action)) = create.requested {
            let path = self.index.files[number].path.clone();
            match self.select(Some(path)) {
                Ok(()) => {
                    self.files.file = None;
                    return self.scene_action(number, action);
                }
                Err(error) => self.failure(error),
            }
        }
        None
    }

    fn show_filter(&mut self, ui: &mut egui::Ui) {
        let mut query = Cow::Borrowed(self.query.as_str());
        let mut kind = self.kind;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut query)
                    .hint_text(if self.area == Area::Sources {
                        "Search sources"
                    } else {
                        "Search assets"
                    })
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

    fn show_selection_actions(&mut self, ui: &mut egui::Ui, create: &mut SceneCreation) {
        let selected = self.detail_index();
        if self.area == Area::Sources {
            let import = selected
                .map(|number| &self.index.files[number])
                .filter(|file| file.kind.accepts_import(&file.path));
            if ui
                .add_enabled(import.is_some(), egui::Button::new("Import source…"))
                .on_hover_text("Set the type and asset ID for this source")
                .clicked()
                && let Some(file) = import
            {
                self.form.use_source(&file.path, file.kind);
            }
            return;
        }
        let source = selected
            .and_then(|number| self.index.primary_source(number))
            .and_then(|path| self.index.find(path));
        ui.horizontal_wrapped(|ui| {
            self.placement_button(ui, selected, create);
            if let Some(number) = source
                && ui.button("Show source").clicked()
            {
                self.reveal_row(number);
            }
        });
    }

    fn show_list(
        &mut self,
        ui: &mut egui::Ui,
        create: &mut SceneCreation,
    ) -> Option<(usize, bool)> {
        let mut selection = None;
        let height = row_height(ui);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("asset-rows", self.area))
            .auto_shrink([false, true]);
        if let Some(position) = self.take_selection_scroll() {
            scroll = scroll
                .vertical_scroll_offset(position as f32 * (height + ui.spacing().item_spacing.y));
        }
        scroll.show_rows(ui, height, self.displayed().len(), |ui, visible| {
            #[cfg(test)]
            {
                self.drawn_rows = visible.len();
            }
            for position in visible {
                let number = self.displayed()[position];
                let file = &self.index.files[number];
                let name = asset_name(file);
                let kind = asset_type_label(file.kind, file.source, self.index.problems[number]);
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
        if self.area == Area::Files {
            self.selected_index().filter(|&number| {
                self.index.files[number].path.parent() == Some(self.files.path.as_path())
            })
        } else {
            self.displayed_selection()
        }
    }

    fn show_details_window(&mut self, ui: &mut egui::Ui, create: &mut SceneCreation) {
        if !self.details_open {
            return;
        }
        let asset = self.detail_index();
        let file = (self.area == Area::Files)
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
        let mut reveal = None;
        let mesh_preview = asset.is_some_and(|number| self.mesh_preview_available(number));
        if !mesh_preview {
            self.mesh_preview.tab_open = false;
        }
        let height = if mesh_preview {
            410.0
        } else if asset.is_some_and(|number| !self.index.files[number].dependencies.is_empty()) {
            320.0
        } else {
            220.0
        };
        egui::Window::new("Asset details")
            .id(ui.make_persistent_id("asset-details"))
            .open(&mut open)
            .default_pos(position)
            .default_width(width)
            .default_height(height)
            .max_height(if mesh_preview { height } else { 380.0 })
            .vscroll(true)
            .show(ui.ctx(), |ui| {
                if let Some(number) = asset {
                    if mesh_preview {
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.mesh_preview.tab_open, false, "Overview");
                            ui.selectable_value(
                                &mut self.mesh_preview.tab_open,
                                true,
                                "Preview & materials",
                            );
                        });
                        ui.separator();
                    }
                    if self.mesh_preview.tab_open {
                        reveal = self.show_mesh_preview(ui, number);
                    } else {
                        reveal = self.show_detail(ui, number, create);
                        self.show_move(ui, number);
                        self.show_reimport(ui, number);
                    }
                } else if let Some(path) = &file {
                    ui.label(path_label(path));
                    ui.weak(super::files::file_type_label(path));
                }
            });
        if open && let Some(number) = reveal {
            self.reveal_row(number);
        }
        self.details_open = open;
    }

    fn show_reimport(&mut self, ui: &mut egui::Ui, number: usize) {
        let file = &self.index.files[number];
        let (path, changed, recook) = if file.source {
            let actions = self.source_reimport_actions.filter(|actions| {
                actions.generation == self.scan_generation && actions.row == number
            });
            let actions = actions.unwrap_or_else(|| {
                SourceReimportActions::new(&self.index, self.scan_generation, number)
            });
            self.source_reimport_actions = Some(actions);
            (Some(file.path.clone()), actions.changed, actions.recook)
        } else if file.kind.is_cooked() {
            let path = self.index.detail(number).find_map(|dependency| {
                (dependency.source && dependency.state == DependencyState::Changed)
                    .then_some(dependency.path)
                    .flatten()
            });
            (path, true, false)
        } else {
            return;
        };
        let Some(path) = path else { return };
        for (available, label, recook_current) in [
            (changed, "Reimport changed dependents", false),
            (recook, "Recook dependents", true),
        ] {
            if available
                && ui
                    .add_enabled(!self.is_busy(), egui::Button::new(label))
                    .on_hover_text(path.display().to_string())
                    .clicked()
            {
                let result = source::portable_path(&path).and_then(|source| {
                    self.start_reimport(super::ReimportRequest {
                        source,
                        cooker: self.form.cooker_path(),
                        recook_current,
                    })
                });
                if let Err(error) = result {
                    self.failure(error);
                }
            }
        }
    }

    fn show_folder(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        ui.menu_button("Folder", |ui| {
            if ui
                .selectable_label(self.folder.is_empty(), "All folders")
                .clicked()
            {
                self.folder.clear();
                changed = true;
                ui.close();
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
            self.rebuild_displayed();
        }
        if !self.folder.trim().is_empty() {
            ui.add(egui::Label::new(self.folder.trim()).truncate());
        }
    }

    fn show_job(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if self.area != Area::Files {
                self.show_folder(ui);
                let count = self.displayed().len();
                let noun = match (self.area, count) {
                    (Area::Assets, 1) => "asset",
                    (Area::Assets, _) => "assets",
                    (Area::Sources, 1) => "source file",
                    (Area::Sources, _) => "source files",
                    (Area::Files, _) => unreachable!(),
                };
                if self.generated_texture_count != 0 {
                    let mut shown = self.show_generated_textures;
                    if ui
                        .checkbox(
                            &mut shown,
                            format!("Generated ({})", self.generated_texture_count),
                        )
                        .on_hover_text("Show the textures generated for imported glTF materials")
                        .changed()
                    {
                        self.set_generated_textures(shown);
                    }
                }
                ui.weak(format!("{count} {noun}"));
            }
            if let Some(job) = &self.job {
                ui.spinner();
                if job.progress.cancelled() {
                    ui.label("Cancelling…");
                } else {
                    ui.label(format!(
                        "{}, {}",
                        job.kind.label(),
                        job.progress.processed()
                    ));
                    if ui.button("Cancel").clicked() {
                        self.cancel();
                    }
                }
            }
        });
        let mut reveal = None;
        match &self.outcome {
            Outcome::Ready => {}
            Outcome::Imported(id) => {
                ui.label(format!("Imported {id}"));
            }
            Outcome::Intake(report) => {
                if report.opened_sources == 1 {
                    ui.label("Opened source in Scripts");
                } else if report.opened_sources > 1 {
                    ui.label(format!(
                        "Opened {} sources in Scripts",
                        report.opened_sources
                    ));
                }
                for (label, assets) in [("Imported", &report.imported), ("Reused", &report.reused)]
                {
                    match assets.as_slice() {
                        [] => {}
                        [id] => {
                            ui.label(format!("{label} {id}"));
                        }
                        _ => {
                            ui.menu_button(format!("{label} {} assets", assets.len()), |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(220.0)
                                    .show(ui, |ui| {
                                        for id in assets {
                                            let indexed = self.index.move_row(id, true);
                                            if ui
                                                .add_enabled(
                                                    indexed.is_some(),
                                                    egui::Button::new(id.as_str()),
                                                )
                                                .on_hover_text("Reveal this asset in the browser")
                                                .clicked()
                                            {
                                                reveal = indexed;
                                                ui.close();
                                            }
                                        }
                                    });
                            });
                        }
                    }
                }
                if let Some(error) = report.errors.first() {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                    if report.errors.len() > 1 {
                        ui.label(format!(
                            "{} more files could not be imported",
                            report.errors.len() - 1
                        ))
                        .on_hover_text(report.errors[1..].join("\n"));
                    }
                }
            }
            Outcome::Reimported(report) => {
                ui.label(format!("Reimported {} assets.", report.assets.len()));
                match &self.reimport_notice.status {
                    PreviewRefresh::Idle | PreviewRefresh::Updated => {}
                    PreviewRefresh::Pending | PreviewRefresh::Loading => {
                        ui.weak("Refreshing editor assets…");
                    }
                    PreviewRefresh::AfterPlay => {
                        ui.weak("Editor assets refresh after Play stops.");
                    }
                    PreviewRefresh::AfterEdit => {
                        ui.weak("Editor assets refresh when the current edit ends.");
                    }
                    PreviewRefresh::Failed(error) => {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            "Preview refresh failed. See details.",
                        )
                        .on_hover_text(error);
                    }
                }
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
        if let Some(number) = reveal {
            self.reveal_row(number);
        }
        if let Some(warning) = &self.move_warning {
            ui.colored_label(ui.visuals().warn_fg_color, warning);
        }
    }

    fn show_import_window(&mut self, ctx: &egui::Context) {
        if !self.form.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Import options")
            .id(egui::Id::new(("asset-import-options", &self.root)))
            .open(&mut open)
            .default_width(420.0)
            .max_height(360.0)
            .vscroll(true)
            .show(ctx, |ui| self.show_import(ui));
        self.form.open = open;
        if !open {
            self.form.texture_encoding = None;
        }
    }

    fn show_import(&mut self, ui: &mut egui::Ui) {
        let form = &mut self.form;
        ui.weak("Drop files onto Assets to copy and import them.");
        texture_policy::choose(ui, &mut form.texture_encoding, None);
        ui.weak(
            "For the next static mesh import or drop. Overrides stay with the mesh on reimport.",
        );
        ui.separator();
        #[cfg(windows)]
        let mut browse = false;
        ui.horizontal_wrapped(|ui| {
            let previous_kind = form.kind;
            egui::ComboBox::from_id_salt("asset-import-kind")
                .selected_text(form.kind.map_or("Import type", BrowserKind::label))
                .show_ui(ui, |ui| {
                    for kind in BrowserKind::IMPORT_TYPES {
                        ui.selectable_value(&mut form.kind, Some(kind), kind.label());
                    }
                });
            let source = ui.add(
                egui::TextEdit::singleline(&mut form.source)
                    .hint_text("source/file")
                    .desired_width(150.0)
                    .char_limit(122),
            );
            if form.kind != previous_kind || source.changed() {
                form.suggest_id();
            }
            #[cfg(windows)]
            {
                browse = ui.button("Browse…").clicked();
            }
            if ui
                .add(
                    egui::TextEdit::singleline(&mut form.id)
                        .hint_text("Asset ID")
                        .desired_width(100.0)
                        .char_limit(255),
                )
                .changed()
            {
                form.suggested_id = None;
            }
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
                BrowserKind::Texture => "PNG, JPEG or KTX2",
                BrowserKind::Animation => "Skinned glTF or GLB, or animation JSON",
                BrowserKind::Environment => "2:1 equirectangular HDR, PNG or JPEG",
                BrowserKind::Font => "TrueType TTF or OpenType OTF",
                _ => unreachable!("import form kind"),
            });
            if kind == BrowserKind::Mesh {
                ui.checkbox(&mut form.mesh_lods, "Generate mesh LODs");
            }
        }
        #[cfg(windows)]
        if browse {
            match super::import::browse_source(&self.root, self.form.kind) {
                Ok(Some((path, kind))) => self.form.use_source(&path, kind),
                Ok(None) => {}
                Err(error) => self.failure(error),
            }
        }
        let can_cook = !self.is_busy() && self.form.kind.is_some();
        if ui
            .add_enabled(can_cook, egui::Button::new("Cook new asset"))
            .clicked()
        {
            let result = (|| {
                let id = AssetId::parse(self.form.id.trim())?;
                self.start_import(ImportRequest {
                    kind: self.form.kind.expect("selected import type"),
                    source: self.form.source.trim().into(),
                    id,
                    cooker: self.form.cooker_path(),
                    mesh_lods: self.form.kind == Some(BrowserKind::Mesh) && self.form.mesh_lods,
                    texture_encoding: self
                        .form
                        .texture_encoding
                        .filter(|_| self.form.kind == Some(BrowserKind::Mesh)),
                })
            })();
            if let Err(error) = result {
                self.failure(error);
            } else if self.form.kind == Some(BrowserKind::Mesh) {
                self.form.texture_encoding = None;
            }
        }
    }

    fn show_detail(
        &mut self,
        ui: &mut egui::Ui,
        number: usize,
        create: &mut SceneCreation,
    ) -> Option<usize> {
        let file = &self.index.files[number];
        ui.label(path_label(&file.path));
        ui.weak(file.kind.label());
        if let Some(id) = &file.id {
            ui.monospace(id.as_str());
        }
        self.scene_buttons(ui, number, create);
        if let Some(error) = file.error.as_deref().or(self.index.identity_error(number)) {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if file.source
            && file.kind.accepts_import(&file.path)
            && ui.button("Use as import source").clicked()
        {
            self.form.use_source(&file.path, file.kind);
        }
        if file.source
            && source::is_gltf(&file.path)
            && ui.button("Use as animation source").clicked()
        {
            self.form.use_source(&file.path, BrowserKind::Animation);
        }
        if let Some((path, hash)) = self.thumbnail_key() {
            let path = path.to_owned();
            if let Some(image) = thumbnail_texture(ui, self.thumbnails.get_mut(), &path, hash) {
                ui.image(image);
            }
        }
        if let Some(font) = &file.font_metadata {
            ui.separator();
            ui.strong("Font-declared metadata");
            for (label, text) in [
                ("Family", &font.family),
                ("Copyright", &font.copyright),
                ("License", &font.license),
                ("License URL", &font.license_url),
            ] {
                if let Some(text) = text {
                    ui.horizontal_wrapped(|ui| {
                        ui.weak(label);
                        ui.add(egui::Label::new(text).wrap());
                    });
                }
            }
        }
        dependencies::show(ui, self, number)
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
        Cow::Owned(format!("{label}{source}, {problems} issues"))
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
