use eframe::egui;

use super::{Profiler, Sample, view::duration_text};

// The sample at a plot position or row can change before pointer release.
pub(super) fn select_frame(response: &egui::Response) -> bool {
    let primary = egui::PointerButton::Primary;
    if response.is_pointer_button_down_on() || response.clicked_by(primary) {
        response.ctx.input(|i| i.pointer.button_pressed(primary))
    } else {
        response.clicked()
    }
}

impl Profiler {
    pub(super) fn sample_by_id(&self, id: u64) -> Option<&Sample> {
        self.pinned
            .as_deref()
            .filter(|sample| sample.id == id)
            .or_else(|| self.samples.iter().rev().find(|sample| sample.id == id))
    }

    pub(super) fn displayed_sample(&self) -> Option<&Sample> {
        self.pinned.as_deref().or_else(|| self.samples.back())
    }

    pub(super) fn pin_sample(&mut self, id: u64) {
        if let Some(sample) = self.sample_by_id(id) {
            self.pinned = Some(Box::new(sample.clone()));
        }
    }

    pub(super) fn peak_cpu(&self) -> Option<u64> {
        self.samples
            .iter()
            .max_by_key(|s| s.viewport_cpu_ns)
            .map(|s| s.id)
    }

    pub(super) fn peak_gpu(&self) -> Option<u64> {
        self.samples
            .iter()
            .filter_map(|s| Some((s.gpu_viewport_ns?, s.id)))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }

    pub(super) fn frame_controls(&mut self, ui: &mut egui::Ui) {
        let Some(latest) = self.samples.back().map(|s| s.id) else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            for (name, id) in [
                ("Pin latest", Some(latest)),
                ("Pin peak CPU", self.peak_cpu()),
                ("Pin peak GPU", self.peak_gpu()),
            ] {
                if ui
                    .add_enabled(id.is_some(), egui::Button::new(name))
                    .on_disabled_hover_text("No GPU timings in the current capture")
                    .clicked()
                    && let Some(id) = id
                {
                    self.pin_sample(id);
                }
            }
            if self.pinned.is_some() && ui.button("Follow latest").clicked() {
                self.pinned = None;
            }
        });
        let Some(frame) = self.pinned.as_deref() else {
            return;
        };
        let cpu = duration_text(frame.viewport_cpu_ns as f64, 1e6, "ms");
        let gpu = frame
            .gpu_viewport_ns
            .map_or_else(|| "—".to_owned(), |ns| duration_text(ns, 1e3, "µs"));
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .corner_radius(4)
            .inner_margin(6)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("Pinned #{}", frame.id));
                    ui.label(&frame.scene);
                    ui.label(format!("Tick {}", frame.tick));
                    ui.separator();
                    ui.label(format!("CPU {cpu}"));
                    ui.label(format!("GPU {gpu}"));
                    ui.label(format!("{} draws", frame.submission.draw_calls));
                });
            });
    }
}
