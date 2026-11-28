use std::collections::VecDeque;

use eframe::egui;

use super::{
    Availability, CPU_SCOPE, GPU_SCOPE, Percentiles, Profiler, Sample, view::duration_text,
};
use crate::editor::theme;

impl Profiler {
    pub(super) fn show_overview(
        &self,
        ui: &mut egui::Ui,
        availability: Availability,
        compact: bool,
    ) {
        let summary = self.summary();
        let cpu = |ui: &mut egui::Ui| {
            timing(
                ui,
                CPU_SCOPE,
                summary.viewport_cpu_ns.as_ref(),
                "No samples",
                compact,
                History {
                    samples: &self.samples,
                    value: |sample| Some(sample.viewport_cpu_ns as f64),
                    scale: 1e6,
                    unit: "ms",
                    color: theme::accent(ui),
                },
            );
        };
        let gpu = |ui: &mut egui::Ui| {
            timing(
                ui,
                GPU_SCOPE,
                summary
                    .gpu_viewport_ns
                    .as_ref()
                    .filter(|_| availability.gpu_timestamps),
                if availability.gpu_timestamps {
                    "No samples"
                } else {
                    "Timestamp queries unavailable"
                },
                compact,
                History {
                    samples: &self.samples,
                    value: |sample| sample.gpu_viewport_ns,
                    scale: 1e3,
                    unit: "µs",
                    color: theme::play(ui),
                },
            );
        };
        if compact {
            ui.horizontal_wrapped(|ui| {
                ui.horizontal(cpu);
                ui.separator();
                ui.horizontal(gpu);
            });
        } else {
            cpu(ui);
            gpu(ui);
        }
    }
}

fn timing(
    ui: &mut egui::Ui,
    title: &str,
    percentiles: Option<&Percentiles>,
    empty: &str,
    compact: bool,
    history: History<'_>,
) {
    let heading = |ui: &mut egui::Ui| {
        ui.strong(title);
        if let Some(stats) = percentiles {
            let median = format!("p50 {}", history.format(stats.p50));
            ui.label(egui::RichText::new(median).strong().color(history.color));
            ui.label(format!("p95 {}", history.format(stats.p95)));
            ui.label(format!("p99 {}", history.format(stats.p99)));
        } else {
            ui.weak(empty);
        }
    };
    if compact {
        heading(ui);
        return;
    }
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(5)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(heading);
            if let Some(stats) = percentiles {
                history.plot(ui);
                ui.weak(format!("{} samples", stats.count));
            }
        });
}

struct History<'a> {
    samples: &'a VecDeque<Sample>,
    value: fn(&Sample) -> Option<f64>,
    scale: f64,
    unit: &'static str,
    color: egui::Color32,
}

impl History<'_> {
    fn format(&self, ns: f64) -> String {
        duration_text(ns, self.scale, self.unit)
    }

    fn plot(&self, ui: &mut egui::Ui) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.0), egui::Sense::hover());
        if !ui.is_rect_visible(rect) || rect.width() < 4.0 {
            return;
        }
        let painter = ui.painter_at(rect);
        let rect = rect.shrink(2.0);
        let grid = egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
        for y in [rect.top(), rect.center().y, rect.bottom()] {
            painter.hline(rect.x_range(), y, grid);
        }
        let peak = self
            .samples
            .iter()
            .filter_map(self.value)
            .fold(0.0, f64::max);
        let range = if peak > 0.0 { peak } else { 1.0 };
        let last = self.samples.len() - 1;
        let point = |index, ns| {
            let progress = if last == 0 {
                0.5
            } else {
                index as f32 / last as f32
            };
            egui::pos2(
                rect.left() + progress * rect.width(),
                rect.bottom() - (ns / range) as f32 * rect.height(),
            )
        };
        let stroke = egui::Stroke::new(1.5, self.color);
        let paint_run = |points: Vec<egui::Pos2>| match points.as_slice() {
            [] => {}
            [only] => {
                painter.circle_filled(*only, 2.0, self.color);
            }
            _ => {
                painter.add(egui::Shape::line(points, stroke));
            }
        };
        let mut points = Vec::new();
        for (index, sample) in self.samples.iter().enumerate() {
            if let Some(ns) = (self.value)(sample) {
                points.push(point(index, ns));
            } else {
                paint_run(std::mem::take(&mut points));
            }
        }
        paint_run(points);
        if let Some(hover) = response.hover_pos() {
            let fraction = ((hover.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            let index = (fraction * last as f32).round() as usize;
            let sample = &self.samples[index];
            let duration = (self.value)(sample).map_or_else(
                || "Timing unavailable".to_owned(),
                |ns| {
                    painter.circle_filled(point(index, ns), 2.5, self.color);
                    self.format(ns)
                },
            );
            response.on_hover_text(format!(
                "Sample #{}, {duration}\nPlot range 0–{}",
                sample.id,
                self.format(peak),
            ));
        }
    }
}
