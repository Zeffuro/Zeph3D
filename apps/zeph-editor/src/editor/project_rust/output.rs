use eframe::egui;

use super::{Completed, Diagnostic};

const PAGE_SIZE: usize = 32;

impl Completed {
    pub(super) fn location_controls(&self, ui: &mut egui::Ui) -> Option<usize> {
        let count = self.diagnostics.len();
        if count < 2 {
            return None;
        }
        let previous = ui
            .button("Prev")
            .on_hover_text("Previous compiler location")
            .clicked();
        let position = self.last_location.map_or(0, |i| i + 1);
        let counter = match self.last_location {
            Some(_) => format!("{position}/{count}"),
            None => format!("–/{count}"),
        };
        ui.monospace(counter)
            .on_hover_text("Last opened compiler location");
        let next = ui
            .button("Next")
            .on_hover_text("Next compiler location")
            .clicked();
        if previous {
            Some((self.last_location.unwrap_or(0) + count - 1) % count)
        } else if next {
            Some(position % count)
        } else {
            None
        }
    }

    pub(super) fn output(&mut self, ui: &mut egui::Ui, opening: bool) -> Option<usize> {
        let opening = opening || self.output_page.is_none();
        let count = self.diagnostics.len();
        let errors = self.diagnostics.partition_point(|d| !d.is_warning);
        let warnings = self.diagnostics.len() - errors;
        let mut reveal = if opening { self.last_location } else { None };
        let mut show_log = false;
        if !self.diagnostics.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label("Locations")
                    .on_hover_text("Counts include only the source links in this list.");
                if errors > 0 && ui.button(format!("Errors ({errors})")).clicked() {
                    reveal = Some(0);
                }
                if warnings > 0 && ui.button(format!("Warnings ({warnings})")).clicked() {
                    reveal = Some(errors);
                }
                show_log = ui.button("Log").clicked();
            });
        }
        let page = if opening || reveal.is_some() {
            reveal.unwrap_or(0) / PAGE_SIZE
        } else {
            self.output_page.unwrap_or(0)
        };
        let mut start = page * PAGE_SIZE;
        if count > PAGE_SIZE {
            ui.horizontal_wrapped(|ui| {
                let previous = ui.add_enabled(start > 0, egui::Button::new("Prev page"));
                ui.monospace(format!(
                    "{}–{} of {count}",
                    start + 1,
                    (start + PAGE_SIZE).min(count)
                ));
                let next =
                    ui.add_enabled(start + PAGE_SIZE < count, egui::Button::new("Next page"));
                if previous.clicked() {
                    start -= PAGE_SIZE;
                    reveal = Some(start);
                } else if next.clicked() {
                    start += PAGE_SIZE;
                    reveal = Some(start);
                }
            });
        }
        self.output_page = Some(start / PAGE_SIZE);
        let mut selected = None;
        egui::ScrollArea::vertical()
            .animated(false)
            .max_height(220.0)
            .show(ui, |ui| {
                let summary = ui.label(&self.status);
                if opening && reveal.is_none() {
                    summary.scroll_to_me(Some(egui::Align::TOP));
                }
                for (index, diagnostic) in self
                    .diagnostics
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(PAGE_SIZE)
                {
                    let row = ui.horizontal_wrapped(|ui| {
                        diagnostic.severity(ui, self.last_location == Some(index));
                        if ui
                            .link(&diagnostic.label)
                            .on_hover_text(diagnostic.message.as_ref())
                            .clicked()
                        {
                            selected = Some(index);
                            ui.close();
                        }
                        ui.add(egui::Label::new(diagnostic.message.as_ref()).truncate())
                            .on_hover_text(diagnostic.message.as_ref());
                    });
                    if reveal == Some(index) {
                        row.response.scroll_to_me(if opening {
                            None
                        } else {
                            Some(egui::Align::TOP)
                        });
                    }
                }
                if !self.diagnostics.is_empty() {
                    ui.separator();
                }
                let log = ui.monospace(&self.log);
                if show_log {
                    log.scroll_to_me(Some(egui::Align::TOP));
                }
            });
        selected
    }
}

impl Diagnostic {
    pub(super) fn severity(&self, ui: &mut egui::Ui, current: bool) {
        let text = if self.is_warning {
            egui::RichText::new("Warning").color(ui.visuals().warn_fg_color)
        } else {
            egui::RichText::new("Error").color(ui.visuals().error_fg_color)
        };
        if current {
            ui.label(text.background_color(ui.visuals().selection.bg_fill))
                .on_hover_text("Last opened compiler location");
        } else {
            ui.label(text);
        }
    }
}
