use eframe::egui;

#[cfg(any(feature = "luau", feature = "wasm"))]
use super::ScriptDocument;
use super::{AssetBrowser, Editor, FileAction, ScriptEditor, files::Kind, reference::Reference};

const SIDEBAR_BUTTON_WIDTH: f32 = 27.0;

impl Editor {
    pub(super) fn show_script_toolbar(&mut self, ui: &mut egui::Ui) {
        let button_space = ui.available_width() - SIDEBAR_BUTTON_WIDTH - 2.0;
        let expanded = command_width(
            ui,
            &[
                "New Script…",
                "Save Source",
                "File",
                "Save All",
                "Insert…",
                "Personal snippets…",
                "Go to Line…",
                "Rename Symbol…",
                "API Reference",
                "Enable Luau Tools",
                #[cfg(feature = "wasm")]
                "New Module…",
                #[cfg(feature = "wasm")]
                "Build",
                #[cfg(feature = "wasm")]
                "Build & Play",
                #[cfg(feature = "wasm")]
                "Cancel Build",
            ],
        ) <= button_space;
        let compact =
            command_width(ui, &["New Script…", "Save Source", "File", "Build…"]) > button_space;

        self.prepare_script_tools(ui.ctx());
        ui.horizontal(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            self.script_editor.sidebar_button(ui);
            self.new_script_menu(ui);
            if !compact {
                self.script_editor
                    .save_current_button(ui, &mut self.assets, &mut self.session);
            }
            ui.menu_button("File", |ui| {
                if compact
                    && self.script_editor.save_current_button(
                        ui,
                        &mut self.assets,
                        &mut self.session,
                    )
                {
                    ui.close();
                }
                self.script_editor
                    .file_commands(ui, &self.assets, &mut self.session);
                if !expanded {
                    self.script_toolbar_actions(ui, true);
                }
                #[cfg(feature = "wasm")]
                if compact
                    && let Some(asset) = self.active_rust_asset()
                    && self.rust_build_actions(ui, &asset)
                {
                    ui.close();
                }
            });
            if expanded {
                self.script_toolbar_actions(ui, false);
            }
            #[cfg(feature = "wasm")]
            if !compact && let Some(asset) = self.active_rust_asset() {
                if command_width(ui, &["Build", "Build & Play", "Cancel Build"])
                    <= ui.available_width()
                {
                    self.rust_build_actions(ui, &asset);
                } else {
                    ui.menu_button("Build…", |ui| {
                        if self.rust_build_actions(ui, &asset) {
                            ui.close();
                        }
                    });
                }
            }
        });
    }

    fn prepare_script_tools(&mut self, ctx: &egui::Context) {
        let dock = &mut self.script_editor;
        let Some(index) = dock.active else { return };
        let open = &dock.documents[index];
        if open.is_luau() {
            let root = self
                .document
                .as_ref()
                .map(super::super::Document::project_root_identity);
            dock.language.prepare_luau_tools(ctx, root);
        } else if let Some(root) = open.rust_crate_dir() {
            dock.rust_language.prepare_rust_tools(ctx, root);
        }
    }

    #[cfg(feature = "wasm")]
    fn active_rust_asset(&self) -> Option<zeph_asset::AssetId> {
        let dock = &self.script_editor;
        let open = &dock.documents[dock.active?];
        (Kind::of(&open.id) == Kind::Rust).then(|| open.id.clone())
    }

    fn script_toolbar_actions(&mut self, ui: &mut egui::Ui, in_menu: bool) {
        let dock = &mut self.script_editor;
        if ui
            .add_enabled(dock.is_dirty(), egui::Button::new("Save All"))
            .clicked()
        {
            if let Err(error) = dock.save_all(&mut self.assets, &mut self.session) {
                dock.error = Some(format!("Save All: {error:#}"));
            }
            close_menu(ui, in_menu);
        }
        let open = dock.active.map(|index| &dock.documents[index]);
        if let Some(open) = open {
            #[cfg(any(feature = "luau", feature = "wasm"))]
            if open.can_insert()
                && ui
                    .button("Insert…")
                    .on_hover_text("Insert code for this script (Alt+Enter).")
                    .clicked()
            {
                dock.insertion = Some(super::insertion::Dialog::new(
                    open.revision,
                    !open.is_luau(),
                ));
                close_menu(ui, in_menu);
            }
            if ui.button("Go to Line…").on_hover_text("Ctrl+G").clicked() {
                let language = match Kind::of(&open.id) {
                    Kind::Luau => &mut dock.language,
                    Kind::Rust => &mut dock.rust_language,
                    Kind::Wgsl => &mut dock.shader_language,
                };
                language.open_go_to_line(open.revision);
                close_menu(ui, in_menu);
            }
        }
        if dock
            .active
            .is_some_and(|index| Kind::of(&dock.documents[index].id) != Kind::Wgsl)
            && ui
                .add_enabled(dock.can_start_rename(), egui::Button::new("Rename Symbol…"))
                .on_hover_text("Rename the symbol under the caret (F2)")
                .on_disabled_hover_text("Start language tools to rename a symbol")
                .clicked()
        {
            dock.begin_rename(ui.ctx());
            close_menu(ui, in_menu);
        }
        if ui
            .add_enabled(
                dock.active.is_some(),
                egui::Button::new("Personal snippets…"),
            )
            .on_hover_text("Save selected code or insert from your personal library.")
            .clicked()
        {
            dock.open_personal_snippets(ui.ctx());
            close_menu(ui, in_menu);
        }
        let open = dock.active.map(|index| &dock.documents[index]);
        if ui
            .button("API Reference")
            .on_hover_text("Look up the symbol under the caret with Ctrl+F1.")
            .clicked()
        {
            let kind = open.map_or(Kind::Luau, |open| Kind::of(&open.id));
            dock.reference = Some(Reference::new(kind, None));
            close_menu(ui, in_menu);
        }
        if let Some(open) = open {
            let changed = if open.is_luau() {
                dock.language.luau_tools_button(
                    ui,
                    self.document
                        .as_ref()
                        .map(super::super::Document::project_root_identity),
                )
            } else if let Some(root) = open.rust_crate_dir() {
                dock.rust_language.rust_tools_button(ui, root)
            } else {
                false
            };
            if changed {
                close_menu(ui, in_menu);
            }
        }
        #[cfg(feature = "wasm")]
        if let Some(asset) = self.active_rust_asset() {
            let enabled = self.can_create_rust_module();
            if self.new_rust_module_button(ui, &asset, enabled) {
                close_menu(ui, in_menu);
            }
        }
    }
}

impl ScriptEditor {
    fn sidebar_button(&mut self, ui: &mut egui::Ui) {
        let title = if self.hide_sidebar {
            "Show Scripts Sidebar"
        } else {
            "Hide Scripts Sidebar"
        };
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(SIDEBAR_BUTTON_WIDTH, ui.spacing().interact_size.y),
            egui::Sense::hover(),
        );
        let response = ui.interact(
            rect,
            egui::Id::new("script-sidebar-toggle"),
            egui::Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), title)
        });
        let visuals = ui
            .style()
            .interact_selectable(&response, !self.hide_sidebar);
        ui.painter().rect(
            rect,
            visuals.corner_radius,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
        let icon = egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 11.0));
        let stroke = egui::Stroke::new(1.2, visuals.fg_stroke.color);
        ui.painter()
            .rect_stroke(icon, 1.5, stroke, egui::StrokeKind::Inside);
        let x = icon.left() + 4.5;
        ui.painter().line_segment(
            [
                egui::pos2(x, icon.top() + 0.5),
                egui::pos2(x, icon.bottom() - 0.5),
            ],
            stroke,
        );
        if response.on_hover_text(title).clicked() {
            self.hide_sidebar = !self.hide_sidebar;
        }
    }

    pub(super) fn save_current(
        &mut self,
        assets: &mut AssetBrowser,
        session: &mut super::EditSession,
        index: usize,
    ) {
        let _ = self.save(assets, session, index);
    }

    fn save_current_button(
        &mut self,
        ui: &mut egui::Ui,
        assets: &mut AssetBrowser,
        session: &mut super::EditSession,
    ) -> bool {
        let dirty = self
            .active
            .is_some_and(|index| self.documents[index].is_dirty());
        if ui
            .add_enabled(dirty, egui::Button::new("Save Source"))
            .clicked()
            && let Some(index) = self.active
        {
            self.save_current(assets, session, index);
            return true;
        }
        false
    }

    fn file_commands(
        &mut self,
        ui: &mut egui::Ui,
        assets: &AssetBrowser,
        session: &mut super::EditSession,
    ) {
        let active = self.active;
        for (label, action) in [
            ("Reload from Disk", FileAction::Reload),
            ("Close Script", FileAction::Close),
        ] {
            if ui
                .add_enabled(active.is_some(), egui::Button::new(label))
                .clicked()
                && let Some(index) = active
            {
                self.request_file_action(assets, session, index, action);
                ui.close();
            }
        }
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl ScriptDocument {
    pub(super) fn can_insert(&self) -> bool {
        if self.is_luau() {
            cfg!(feature = "luau")
        } else {
            Kind::of(&self.id) == Kind::Rust && cfg!(feature = "wasm") && self.module.is_none()
        }
    }
}

fn close_menu(ui: &mut egui::Ui, in_menu: bool) {
    if in_menu {
        ui.close();
    }
}

fn command_width(ui: &egui::Ui, labels: &[&str]) -> f32 {
    let spacing = ui.spacing();
    let font = egui::TextStyle::Button.resolve(ui.style());
    ui.fonts_mut(|fonts| {
        labels
            .iter()
            .map(|label| {
                let size = fonts
                    .layout_no_wrap(
                        (*label).to_owned(),
                        font.clone(),
                        egui::Color32::PLACEHOLDER,
                    )
                    .size();
                (size.x + spacing.button_padding.x * 2.0).max(spacing.interact_size.x)
                    + spacing.item_spacing.x
            })
            .sum::<f32>()
    })
}
