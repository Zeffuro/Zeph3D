use std::{fmt::Write, time::Instant};

use eframe::egui;

use super::{Log, LogLevel, Profiler};

pub(super) struct Console {
    start: Instant,
    query: String,
    level: Option<LogLevel>,
    visible: Vec<usize>,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            query: String::new(),
            level: None,
            visible: Vec::new(),
        }
    }
}

impl Profiler {
    pub(in crate::editor) fn show_console(&mut self, ui: &mut egui::Ui, adapter: Option<&str>) {
        let console = &mut self.console;
        let mut copy = false;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut console.query)
                    .hint_text("Search messages")
                    .desired_width(152.0)
                    .char_limit(128),
            );
            for (level, title) in [
                (None, "All"),
                (Some(LogLevel::Status), "Messages"),
                (Some(LogLevel::Error), "Errors"),
            ] {
                ui.selectable_value(&mut console.level, level, title);
            }
            copy = ui
                .add_enabled(!self.logs.is_empty(), egui::Button::new("Copy"))
                .on_hover_text("Copy messages shown by the current filters")
                .clicked();
            if ui
                .add_enabled(!self.logs.is_empty(), egui::Button::new("Clear"))
                .clicked()
            {
                self.logs.clear();
            }
            if let Some(adapter) = adapter {
                ui.weak(adapter);
            }
        });
        ui.separator();

        let query = console.query.trim().to_lowercase();
        console.visible.clear();
        console
            .visible
            .extend(self.logs.iter().enumerate().filter_map(|(index, log)| {
                (console.level.is_none_or(|level| level == log.level)
                    && (query.is_empty() || log.message.to_lowercase().contains(&query)))
                .then_some(index)
            }));
        if copy && !console.visible.is_empty() {
            let mut messages = String::new();
            for &index in &console.visible {
                let log = &self.logs[index];
                let _ = writeln!(
                    messages,
                    "{}  {}  {}",
                    timestamp(console.start, log),
                    level_name(log.level),
                    log.message
                );
            }
            ui.ctx().copy_text(messages);
        }
        if console.visible.is_empty() {
            ui.weak(if self.logs.is_empty() {
                "No messages"
            } else {
                "No matching messages"
            });
            return;
        }
        let height = ui
            .spacing()
            .interact_size
            .y
            .max(ui.text_style_height(&egui::TextStyle::Monospace));
        ui.spacing_mut().scroll.floating = false;
        egui::ScrollArea::vertical()
            .id_salt("console-messages")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show_rows(ui, height, console.visible.len(), |ui, rows| {
                for row in rows {
                    let log = &self.logs[console.visible[row]];
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), height),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.weak(egui::RichText::new(timestamp(console.start, log)).monospace());
                            let tint = if log.level == LogLevel::Error {
                                crate::editor::ERROR
                            } else {
                                crate::editor::ACCENT
                            };
                            ui.colored_label(tint, level_name(log.level));
                            ui.add(
                                egui::Label::new(egui::RichText::new(&log.message).monospace())
                                    .sense(egui::Sense::click())
                                    .truncate()
                                    .show_tooltip_when_elided(false),
                            )
                            .on_hover_ui(|ui| {
                                ui.label(&log.message);
                                if log.truncated {
                                    ui.weak("Message truncated");
                                }
                            })
                            .context_menu(|ui| {
                                if ui.button("Copy message").clicked() {
                                    ui.ctx().copy_text(log.message.clone());
                                    ui.close();
                                }
                            });
                        },
                    );
                }
            });
    }
}

fn level_name(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Status => "Info",
        LogLevel::Error => "Error",
    }
}

fn timestamp(start: Instant, log: &Log) -> String {
    let ms = log.recorded.saturating_duration_since(start).as_millis();
    format!("{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_console_rows_keep_their_pitch_when_the_pointer_moves() {
        let context = egui::Context::default();
        let mut profiler = Profiler::default();
        for index in 0..15 {
            profiler.note_status(&format!("Console message {index}"), None);
        }
        let mut frame = |pointer| {
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520.0, 164.0),
                    )),
                    events: vec![egui::Event::PointerMoved(pointer)],
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.spacing_mut().interact_size.y = 21.0;
                        ui.spacing_mut().item_spacing.y = 3.0;
                        profiler.show_console(ui, None);
                    });
                },
            );
            let mut rows = Vec::new();
            for item in &output.shapes {
                heights(&item.shape, &mut rows);
            }
            rows
        };
        let outside = egui::pos2(545.0, 80.0);
        frame(outside);
        frame(outside);
        let baseline = frame(outside);
        assert!(baseline.len() >= 3, "{baseline:?}");
        assert!(
            baseline
                .windows(2)
                .all(|pair| (pair[1] - pair[0] - 24.0).abs() < 0.1),
            "{baseline:?}"
        );
        assert_eq!(frame(egui::pos2(506.0, 94.0)), baseline);
        assert_eq!(frame(egui::pos2(430.0, 147.0)), baseline);
        assert_eq!(frame(outside), baseline);
    }

    fn heights(shape: &egui::Shape, rows: &mut Vec<f32>) {
        match shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Console message ") => {
                rows.push(text.pos.y)
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| heights(shape, rows)),
            _ => {}
        }
    }
}
