use eframe::egui;
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

use super::{Language, ScriptDocument, Severity, diagnostic_color};
use crate::editor::script_editor::files::Kind;

impl Language {
    pub(in crate::editor::script_editor) fn edit_docked(
        &mut self,
        ui: &mut egui::Ui,
        open: &mut ScriptDocument,
        file_error: Option<&str>,
    ) -> egui::AtomLayoutResponse {
        let footer_height = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let size = egui::vec2(
            ui.available_width(),
            (ui.available_height() - footer_height).max(0.0),
        );
        let source = egui::Rect::from_min_size(ui.next_widget_position(), size);
        let response = ui
            .scope_builder(egui::UiBuilder::new().max_rect(source), |ui| {
                self.edit(ui, open, open.revision)
            })
            .inner;
        #[cfg(feature = "luau")]
        if open.is_luau() {
            let now = std::time::Instant::now();
            if response.changed() {
                open.defer_syntax(now);
            }
            if let Some(delay) = open.poll_syntax(now, self.diagnostic_idle()) {
                ui.ctx().request_repaint_after(delay);
            }
        }
        if response.changed() {
            open.save_error = None;
        }
        self.problem_status(ui, open, open.save_error.as_deref().or(file_error));
        response
    }

    fn problem_status(
        &mut self,
        ui: &mut egui::Ui,
        open: &ScriptDocument,
        file_error: Option<&str>,
    ) {
        let items = self
            .diagnostics
            .as_ref()
            .map_or(&[][..], |diagnostics| diagnostics.items.as_slice());
        let is_shader = Kind::of(&open.id) == Kind::Wgsl;
        let shader_problem = self.shader_diagnostics.problem(open.revision, &open.text);
        let checking_shader =
            is_shader && self.shader_diagnostics.checking(open.revision, &open.text);
        let file_error = file_error.filter(|message| {
            !shader_problem.is_some_and(|problem| {
                let headline = problem
                    .message
                    .split(": ")
                    .next()
                    .unwrap_or(&problem.message);
                message.contains(problem.message.as_str())
                    || message
                        .lines()
                        .any(|line| line.strip_prefix("error: ") == Some(headline))
            })
        });
        #[cfg(feature = "luau")]
        let syntax = open.syntax_error.as_deref();
        #[cfg(not(feature = "luau"))]
        let syntax: Option<&str> = None;
        let limit = if is_shader {
            (open.text.len() > zeph_rhi::project_surface::SOURCE_LIMIT)
                .then_some("Shader exceeds the 64 KiB source limit")
        } else {
            (open.text.len() > MAX_SCRIPT_SOURCE_BYTES)
                .then_some("Script exceeds the 64 KiB source limit")
        };
        let lsp_error = self.error.as_deref();
        let lsp_warning = self
            .worker
            .is_some()
            .then_some(self.diagnostics_error.as_deref())
            .flatten();
        let errors = items
            .iter()
            .filter(|item| item.severity == Severity::Error)
            .count()
            + [file_error, syntax, limit, lsp_error]
                .into_iter()
                .flatten()
                .count()
            + usize::from(shader_problem.is_some());
        let warnings = items
            .iter()
            .filter(|item| item.severity == Severity::Warning)
            .count()
            + usize::from(lsp_warning.is_some());
        let notes = items
            .iter()
            .filter(|item| item.severity == Severity::Note)
            .count();
        let mut jump = None;
        ui.horizontal(|ui| {
            let summary = if errors + warnings + notes == 0 {
                egui::RichText::new("Problems")
            } else {
                let summary = egui::RichText::new(format!(
                    "Problems ({errors} errors, {warnings} warnings, {notes} notes)"
                ));
                summary.color(if errors > 0 {
                    ui.visuals().error_fg_color
                } else {
                    ui.visuals().warn_fg_color
                })
            };
            let response = ui
                .add(egui::Button::new(summary).truncate())
                .on_hover_text("Show script diagnostics");
            egui::Popup::from_toggle_button_response(&response)
                .align(egui::RectAlign::TOP_START)
                .width(ui.available_width().clamp(170.0, 340.0))
                .show(|ui| {
                    egui::ScrollArea::vertical()
                        .max_height(150.0)
                        .show(ui, |ui| {
                            if errors + warnings + notes == 0 {
                                ui.weak(if checking_shader {
                                    "Checking shader…"
                                } else {
                                    "No problems"
                                });
                            }
                            if let Some(problem) = shader_problem {
                                if let Some((line, byte)) = problem.location {
                                    let label = egui::RichText::new(format!(
                                        "Error on line {line}: {}",
                                        problem.message
                                    ))
                                    .color(ui.visuals().error_fg_color);
                                    if ui
                                        .add(egui::Button::new(label).wrap().frame(false))
                                        .on_hover_text("Jump to source")
                                        .clicked()
                                    {
                                        jump = Some(byte);
                                        ui.close();
                                    }
                                } else {
                                    ui.colored_label(ui.visuals().error_fg_color, &problem.message);
                                }
                            }
                            for message in
                                [file_error, syntax, limit, lsp_error].into_iter().flatten()
                            {
                                ui.colored_label(ui.visuals().error_fg_color, message);
                                if is_shader
                                    && let Some(line) = shader_error_line(message)
                                    && let Some(byte) =
                                        super::navigation::line_start(&open.text, line)
                                    && ui.small_button(format!("Go to line {line}")).clicked()
                                {
                                    jump = Some(byte);
                                    ui.close();
                                }
                            }
                            if let Some(message) = lsp_warning {
                                ui.colored_label(ui.visuals().warn_fg_color, message);
                            }
                            for item in items {
                                let label = egui::RichText::new(format!(
                                    "{} on line {}: {}",
                                    item.severity.label(),
                                    item.line + 1,
                                    item.message,
                                ))
                                .color(diagnostic_color(ui, item.severity));
                                if ui
                                    .add(egui::Button::new(label).wrap().frame(false))
                                    .on_hover_text("Jump to source")
                                    .clicked()
                                {
                                    jump = Some(item.bytes.start);
                                    ui.close();
                                }
                            }
                        });
                });
            if open.is_dirty() {
                ui.add(egui::Label::new(egui::RichText::new("Modified").weak()).truncate());
            }
            if let Some(status) = self.definition.status() {
                ui.add(egui::Label::new(egui::RichText::new(status).weak()).truncate());
            }
        });
        if let Some(byte) = jump {
            self.navigation.jump(open.revision, byte);
            ui.ctx().request_repaint();
        }
    }
}

fn shader_error_line(message: &str) -> Option<usize> {
    message.lines().find_map(|line| {
        let (_, location) = line.rsplit_once(".wgsl:")?;
        let (line, _) = location.split_once(':')?;
        line.parse().ok().filter(|line| *line > 0)
    })
}
