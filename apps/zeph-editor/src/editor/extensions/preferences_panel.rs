use super::Editor;
use crate::editor::preferences::{ConsoleTimestamps, DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS};
use anyhow::Result;
use eframe::egui;
use zeph_rhi::AntiAliasing;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Category {
    #[default]
    Appearance,
    Imports,
    Viewport,
    Scripts,
    Shortcuts,
    Console,
    Extensions,
}

impl Category {
    const ITEMS: [(Self, &'static str); 7] = [
        (Self::Appearance, "Appearance"),
        (Self::Imports, "Imports"),
        (Self::Viewport, "Viewport"),
        (Self::Scripts, "Scripts"),
        (Self::Shortcuts, "Shortcuts"),
        (Self::Console, "Console"),
        (Self::Extensions, "Extensions"),
    ];
}

impl Editor {
    pub(in crate::editor) fn show_shortcut_preferences(&mut self) {
        self.extensions.search.clear();
        self.extensions.preferences_category = Category::Shortcuts;
    }

    pub(in crate::editor) fn preferences_panel(&mut self, ui: &mut egui::Ui) {
        ui.add(
            egui::TextEdit::singleline(&mut self.extensions.search)
                .hint_text("Search preferences")
                .desired_width(ui.available_width().min(300.0)),
        );
        let query = self.extensions.search.trim().to_ascii_lowercase();
        if query.is_empty() {
            let before = self.extensions.preferences_category;
            ui.horizontal_wrapped(|ui| {
                for (category, label) in Category::ITEMS {
                    ui.selectable_value(&mut self.extensions.preferences_category, category, label);
                }
            });
            if before == Category::Shortcuts && before != self.extensions.preferences_category {
                self.keymap.discard_draft();
            }
        }
        ui.separator();
        let selected = self.extensions.preferences_category;
        if query.is_empty() && selected == Category::Shortcuts {
            if let Err(error) = self.search_gesture_preference(ui) {
                self.error = Some(format!("Editor preferences: {error:#}"));
            }
            self.keymap.show(ui);
            return;
        }
        let result = egui::ScrollArea::vertical().show(ui, |ui| -> Result<()> {
            let mut found = false;
            let mut matches = |category, terms: &str| {
                let visible = if query.is_empty() {
                    selected == category
                } else {
                    query.split_whitespace().all(|word| terms.contains(word))
                };
                found |= visible;
                visible
            };
            if matches(Category::Appearance, "appearance editor ui font typeface nerd palette color scheme theme") {
                let current = self.extensions.current().appearance.clone();
                if let Some(appearance) = self.extensions.font_edit.show(ui, &current) {
                    self.set_editor_appearance(appearance)?;
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                }
            }
            if matches(Category::Appearance, "appearance asset thumbnails previews mesh texture animation inspector grid") {
                let mut candidate = self.extensions.current().clone();
                let mut show = !candidate.hide_asset_thumbnails;
                if ui.checkbox(&mut show, "Asset thumbnails")
                    .on_hover_text("Show previews in Assets Grid and the Visual Inspector")
                    .changed()
                {
                    candidate.hide_asset_thumbnails = !show;
                    self.extensions.preferences.apply(candidate)?;
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                }
            }
            if matches(Category::Imports, "imports assets gltf glb mesh textures encoding compression always ask drop") {
                let mut candidate = self.extensions.current().clone();
                if ui.checkbox(&mut candidate.ask_mesh_textures, "Always ask about mesh textures").changed() {
                    self.extensions.preferences.apply(candidate)?;
                }
                ui.weak("Choose once when importing new static models from disk or dropping them into the editor. Set the shared default in Project Settings → Imports.");
            }
            if matches(Category::Viewport, "viewport anti-aliasing aa msaa fxaa samples") {
                let mut mode = self.anti_aliasing;
                ui.horizontal_wrapped(|ui| {
                    ui.label("Viewport anti-aliasing");
                    for option in AntiAliasing::SPATIAL {
                        ui.selectable_value(
                            &mut mode,
                            option,
                            crate::editor::viewport::anti_aliasing_label(option),
                        );
                    }
                });
                if mode != self.anti_aliasing {
                    self.set_workspace_aa(mode)?;
                }
            }
            if matches(Category::Viewport, "viewport resolution adaptive render scale") {
                use crate::editor::viewport::ResolutionMode;
                let current = self.extensions.current().viewport_resolution;
                let mut mode = current;
                ui.horizontal_wrapped(|ui| {
                    ui.label("Viewport resolution");
                    ui.selectable_value(&mut mode, ResolutionMode::Fixed, "Fixed 960×600");
                    ui.selectable_value(&mut mode, ResolutionMode::Adaptive, "Adaptive")
                        .on_hover_text(
                            "Fit smaller docks while keeping scene and UI coordinates stable",
                        );
                });
                if mode != current {
                    self.set_workspace_viewport_resolution(mode)?;
                }
            }
            if matches(Category::Viewport, "viewport construction grid axes guides") {
                let mut visible = self.extensions.current().construction_grid;
                if ui.checkbox(&mut visible, "Construction grid").changed() {
                    self.set_workspace_construction_grid(visible)?;
                }
            }
            if matches(Category::Viewport, "viewport scene hide cursor right mouse button rmb fly navigation") {
                let mut candidate = self.extensions.current().clone();
                if ui.checkbox(&mut candidate.hide_scene_rmb_cursor, "Hide cursor during Scene right-drag")
                    .on_hover_text("Controls the editor cursor while flying through Scene view.")
                    .changed()
                {
                    self.extensions.preferences.apply(candidate)?;
                }
            }
            if matches(Category::Viewport, "viewport play save all project scripts") {
                let mut candidate = self.extensions.current().clone();
                if ui.checkbox(&mut candidate.save_before_play, "Save all before Play")
                    .on_hover_text("Save the project and open script edits before starting Play.")
                    .changed()
                {
                    self.extensions.preferences.apply(candidate)?;
                }
            }
            if matches(Category::Scripts, "scripts luau diagnostics delay syntax checking errors typing debounce language server") {
                self.script_diagnostic_delay_preference(ui)?;
            }
            if matches(Category::Scripts, "scripts rainbow bracket colors matching nesting parentheses") {
                let mut candidate = self.extensions.current().clone();
                if ui.checkbox(&mut candidate.script_bracket_colors, "Rainbow brackets").changed() {
                    self.extensions.preferences.apply(candidate)?;
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                }
            }
            if matches(Category::Shortcuts, "keyboard shortcuts keymap hotkeys bindings")
                && ui.button("Keyboard shortcuts").clicked()
            {
                self.show_shortcut_preferences();
            }
            if matches(Category::Shortcuts, "double shift search everywhere gesture") {
                self.search_gesture_preference(ui)?;
            }
            #[cfg(feature = "wasm")]
            if matches(Category::Scripts, "scripts rust cargo incremental compilation build cache disk space") {
                let mut candidate = self.extensions.current().clone();
                if ui.checkbox(&mut candidate.rust_incremental, "Incremental Rust builds")
                    .on_hover_text("Keep additional compiler files to speed up some rebuilds. Uses more disk space.")
                    .changed()
                {
                    self.extensions.preferences.apply(candidate)?;
                }
            }
            if matches(Category::Console, "console log timestamp wall clock local utc elapsed time") {
                let mut candidate = self.extensions.current().clone();
                let mode = &mut candidate.console_timestamps;
                let before = *mode;
                ui.horizontal_wrapped(|ui| {
                    ui.label("Console timestamps");
                    ui.selectable_value(mode, ConsoleTimestamps::WallClock, "Wall clock")
                        .on_hover_text("Local clock time when available. UTC is labeled.");
                    ui.selectable_value(mode, ConsoleTimestamps::Elapsed, "Elapsed")
                        .on_hover_text("Time since the Console started");
                });
                if *mode != before {
                    self.extensions.preferences.apply(candidate)?;
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                }
            }
            let mut toggle = None;
            for status in self.extensions.registry.status() {
                if matches(Category::Extensions, &format!("extensions {}", status.owner))
                {
                    let mut enabled = status.requested;
                    if ui.checkbox(&mut enabled, status.owner).changed() {
                        toggle = Some((status.owner.to_owned(), enabled));
                    }
                    if let Some(reason) = &status.reason {
                        ui.label(reason);
                    }
                }
            }
            for (package, requested, reason) in self.extensions.packages.statuses(&self.extensions.current().enabled_extensions) {
                if matches(Category::Extensions, &format!("extensions packages {}", package.owner)) {
                    let mut enabled = requested;
                    if ui.checkbox(&mut enabled, &package.owner).changed() {
                        toggle = Some((package.owner.clone(), enabled));
                    }
                    if let Some(reason) = reason {
                        ui.label(reason);
                    }
                }
            }
            if let Some((owner, enabled)) = toggle {
                self.set_extension_enabled(&owner, enabled)?;
            }
            if matches(Category::Extensions, "extensions install local plugin package manifest") {
                ui.add(egui::TextEdit::singleline(&mut self.extensions.packages.path)
                    .char_limit(4096).hint_text("Local package manifest path"));
                let path = self.extensions.packages.path.trim();
                if ui.add_enabled(!path.is_empty(), egui::Button::new("Install package"))
                    .on_hover_text("Grants scene access, an undoable entity command, and optional Wasm actor behavior")
                    .clicked()
                {
                    let path = std::path::PathBuf::from(path);
                    self.install_extension_package(&path)?;
                    self.extensions.packages.path.clear();
                }
                for problem in &self.extensions.packages.problems {
                    ui.label(problem);
                }
            }
            if !found {
                ui.label("No matching preferences");
            }
            Ok(())
        });
        ui.separator();
        let result = result.inner.and_then(|()| {
            if ui.button("Reset workspace preferences").clicked() {
                self.reset_workspace_preferences()?;
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            Ok(())
        });
        if let Err(error) = result {
            self.error = Some(format!("Preferences: {error:#}"));
        }
    }

    fn search_gesture_preference(&mut self, ui: &mut egui::Ui) -> Result<()> {
        let mut candidate = self.extensions.current().clone();
        if ui
            .checkbox(
                &mut candidate.search_double_shift,
                "Double Shift opens Search Everywhere",
            )
            .changed()
        {
            self.extensions.preferences.apply(candidate)?;
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
        Ok(())
    }

    fn script_diagnostic_delay_preference(&mut self, ui: &mut egui::Ui) -> Result<()> {
        let current = self.extensions.current().script_diagnostic_delay_ms;
        let mut delay = current;
        ui.horizontal_wrapped(|ui| {
            ui.label("Diagnostics delay");
            egui::ComboBox::from_id_salt("script-diagnostics-delay")
                .selected_text(diagnostic_delay_label(delay))
                .show_ui(ui, |ui| {
                    for option in [
                        0,
                        150,
                        300,
                        DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS,
                        750,
                        1000,
                        2000,
                    ] {
                        ui.selectable_value(&mut delay, option, diagnostic_delay_label(option));
                    }
                });
        });
        ui.label("Wait after typing before checking the script for errors.");
        if current != delay {
            let mut candidate = self.extensions.current().clone();
            candidate.script_diagnostic_delay_ms = delay;
            self.extensions.preferences.apply(candidate)?;
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
        Ok(())
    }
}

fn diagnostic_delay_label(delay: u16) -> String {
    match delay {
        0 => "Immediately".to_owned(),
        DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS => format!("{delay} ms (default)"),
        _ => format!("{delay} ms"),
    }
}
