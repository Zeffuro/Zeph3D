use anyhow::{Result, ensure};
use eframe::egui;
use serde::Deserialize;

use super::{Editor, EditorApp, Panel, SAVE};

pub(in crate::editor) const PANELS: [Panel; 3] =
    [Panel::ProjectSettings, Panel::Preferences, Panel::Export];

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::editor) enum Operation {
    Open,
    Dock,
    Close,
}

#[derive(Default)]
pub(in crate::editor) struct ToolWindows {
    open: Vec<OpenWindow>,
}

struct OpenWindow {
    panel: Panel,
    focus: bool,
}

impl ToolWindows {
    pub fn contains(&self, panel: Panel) -> bool {
        self.open.iter().any(|window| window.panel == panel)
    }

    fn focus(&mut self, panel: Panel) -> bool {
        if let Some(window) = self.open.iter_mut().find(|window| window.panel == panel) {
            window.focus = true;
            true
        } else {
            false
        }
    }

    fn open(&mut self, panel: Panel) {
        if !self.focus(panel) {
            self.open.push(OpenWindow { panel, focus: true });
        }
    }

    fn close(&mut self, panel: Panel) {
        self.open.retain(|window| window.panel != panel);
    }
}

fn viewport_id(panel: Panel) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("zeph-tool-window", panel))
}

impl EditorApp {
    pub(super) fn open_tool(&mut self, panel: Panel) -> Result<()> {
        if panel == Panel::Export || PANELS.contains(&panel) && !self.layout.panel_visible(panel) {
            self.tool_window(panel, Operation::Open)
        } else {
            self.activate_panel(panel)
        }
    }

    pub(in crate::editor) fn activate_panel(&mut self, panel: Panel) -> Result<()> {
        self.ensure_panel_available(panel)?;
        if !self.tool_windows.focus(panel) {
            self.layout.activate_panel(panel)?;
        }
        self.viewport_focused = false;
        Ok(())
    }

    pub(in crate::editor) fn set_panel_visible(
        &mut self,
        panel: Panel,
        visible: bool,
    ) -> Result<()> {
        if visible {
            self.ensure_panel_available(panel)?;
        } else {
            if panel == Panel::Preferences {
                self.editor.keymap.discard_draft();
            }
            self.close_tool_window(panel);
        }
        if !self.tool_windows.contains(panel) {
            self.layout.set_panel_visible(panel, visible);
        }
        self.viewport_focused = false;
        Ok(())
    }

    pub(in crate::editor) fn tool_window(
        &mut self,
        panel: Panel,
        operation: Operation,
    ) -> Result<()> {
        ensure!(
            PANELS.contains(&panel),
            "{} cannot open in a separate window",
            panel.label()
        );
        match operation {
            Operation::Open => {
                self.editor.cancel_rebind_in(egui::ViewportId::ROOT);
                self.layout.set_panel_visible(panel, false);
                self.tool_windows.open(panel);
                self.viewport_focused = false;
            }
            Operation::Dock => {
                self.close_tool_window(panel);
                self.activate_panel(panel)?;
            }
            Operation::Close => {
                if panel == Panel::Preferences {
                    self.editor.keymap.discard_draft();
                }
                self.close_tool_window(panel);
            }
        }
        Ok(())
    }

    fn close_tool_window(&mut self, panel: Panel) {
        if self.tool_windows.contains(panel) {
            self.editor.cancel_rebind_in(viewport_id(panel));
            self.tool_windows.close(panel);
        }
    }

    pub(in crate::editor) fn close_tool_windows(&mut self) {
        for panel in PANELS {
            self.close_tool_window(panel);
        }
    }

    pub(super) fn show_tool_windows(&mut self, ctx: &egui::Context) {
        let enabled = !self.confirm_close && self.document_dialog.is_none();
        let export_enabled = enabled && !self.close_after_export;
        let mut export_action = None;
        let mut outcomes = [None; PANELS.len()];
        for (window, outcome) in self.tool_windows.open.iter_mut().zip(&mut outcomes) {
            let panel = window.panel;
            let focus = std::mem::take(&mut window.focus);
            let builder = egui::ViewportBuilder::default()
                .with_icon(crate::app_icon())
                .with_title(format!("{} — Zeph3D", panel.label()))
                .with_inner_size(if panel == Panel::Export {
                    [800.0, 640.0]
                } else {
                    [720.0, 560.0]
                })
                .with_min_inner_size([420.0, 360.0]);
            let operation =
                ctx.show_viewport_immediate(viewport_id(panel), builder, |ui, class| {
                    let embedded = class == egui::ViewportClass::EmbeddedWindow;
                    if !embedded && ui.input(|input| input.viewport().close_requested()) {
                        return Some(Operation::Close);
                    }
                    if focus && !embedded {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                    let mut contents = |ui: &mut egui::Ui| {
                        if panel == Panel::Export {
                            let root = self.editor.document.as_ref().map(super::Document::root);
                            let available = export_enabled
                                && root.is_some()
                                && !self.editor.session.has_active_transaction();
                            let dock = ui
                                .add_enabled_ui(enabled, |ui| {
                                    ui.button("Dock in workbench").clicked()
                                })
                                .inner;
                            ui.separator();
                            export_action = self.exporter.show(
                                ui,
                                available,
                                root,
                                &self.editor.extensions.current().export_presets,
                                self.editor.session.project().nvidia().is_some(),
                            );
                            dock.then_some(Operation::Dock)
                        } else {
                            window_contents(ui, &mut self.editor, panel, enabled)
                        }
                    };
                    if embedded {
                        return contents(ui);
                    }
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::new()
                                .fill(ui.visuals().panel_fill)
                                .inner_margin(12),
                        )
                        .show(ui, contents)
                        .inner
                });
            *outcome = operation.map(|operation| (panel, operation));
        }
        if let Some(action) = export_action {
            self.dispatch_export_action(action);
        }
        for (panel, operation) in outcomes.into_iter().flatten() {
            if let Err(error) = self.tool_window(panel, operation) {
                self.editor.error = Some(format!("{}: {error:#}", panel.label()));
            }
            ctx.request_repaint();
        }
    }
}

fn window_contents(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    panel: Panel,
    enabled: bool,
) -> Option<Operation> {
    let dock = ui
        .add_enabled_ui(enabled, |ui| {
            let dock = ui
                .horizontal(|ui| {
                    let dock = ui.button("Dock in workbench").clicked();
                    if panel == Panel::ProjectSettings {
                        editor.tool_action(ui, SAVE, Some("Save project"));
                    }
                    dock
                })
                .inner;
            ui.separator();
            if let Some(error) = &editor.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            settings_panel(editor, ui, panel);
            dock
        })
        .inner;
    if enabled && !editor.show_rebind_dialog(ui.ctx()) && panel == Panel::ProjectSettings {
        editor.handle_project_settings_shortcut(ui.ctx());
    }
    dock.then_some(Operation::Dock)
}

pub(super) fn settings_panel(editor: &mut Editor, ui: &mut egui::Ui, panel: Panel) {
    match panel {
        Panel::ProjectSettings => editor.project_settings_panel(ui),
        Panel::Preferences => editor.preferences_panel(ui),
        _ => unreachable!("only settings panels use the tool window host"),
    }
}
