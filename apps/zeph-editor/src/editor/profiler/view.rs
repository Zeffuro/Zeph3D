use eframe::egui;

use super::{
    Availability, CPU_SCOPE, GPU_SCOPE, GpuMemorySample, LogLevel, Percentiles, Profiler, Resources,
};

impl Profiler {
    pub(in crate::editor) fn show(
        &mut self,
        ui: &mut egui::Ui,
        availability: Availability,
        resources: impl FnOnce() -> Option<Resources>,
        capture_gpu_memory: Option<impl FnOnce() -> GpuMemorySample>,
        collider_overlay: bool,
    ) -> Option<bool> {
        let mut requested = self.enabled();
        let mut overlay = collider_overlay;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.checkbox(&mut requested, "Capture").changed() {
                    self.set_enabled(requested);
                }
                if ui
                    .add_enabled(
                        !self.samples.is_empty() || self.gpu_memory.is_some(),
                        egui::Button::new("Clear samples"),
                    )
                    .clicked()
                {
                    self.clear_samples();
                }
                ui.add_enabled(
                    availability.collider_overlay,
                    egui::Checkbox::new(&mut overlay, "Collider view"),
                )
                .on_disabled_hover_text("Unavailable for this scene");
            });
            if self.enabled() && !self.active() {
                ui.weak("Capture requires a visible viewport");
            }

            let summary = self.summary();
            let cpu = percentile_text(summary.viewport_cpu_ns.as_ref(), 1e6, "ms");
            let gpu = if availability.gpu_timestamps {
                percentile_text(summary.gpu_viewport_ns.as_ref(), 1e3, "µs")
            } else {
                "Unavailable on this viewport".to_owned()
            };
            ui.label(format!("{CPU_SCOPE}  {cpu}"));
            ui.label(format!("{GPU_SCOPE}  {gpu}"));

            self.show_render_graph(ui);
            let latest = self.samples.back();
            ui.collapsing("Latest submission", |ui| {
                let Some(sample) = latest else {
                    ui.weak("No samples");
                    return;
                };
                let submission = &sample.submission;
                ui.label(format!(
                    "{} · Tick {} · Sample {}",
                    sample.scene, sample.tick, sample.id
                ));
                ui.label(format!("Draw calls  {}", submission.draw_calls));
                ui.label(format!(
                    "Textured draw calls  {}",
                    submission.textured_draw_calls
                ));
                if submission.masked_draw_calls != 0 || submission.blended_draw_calls != 0 {
                    ui.label(format!("Masked draws  {}", submission.masked_draw_calls));
                    ui.label(format!("Blended draws  {}", submission.blended_draw_calls));
                }
                if submission.alpha_coverage_draw_calls != 0 {
                    ui.label(format!(
                        "Alpha-to-coverage draws  {}",
                        submission.alpha_coverage_draw_calls
                    ));
                }
                if let Some(count) = submission
                    .indexed_blend_instances
                    .filter(|&count| count > 0)
                {
                    ui.label(format!("Indexed blend instances  {count}"));
                }
                if let Some(mode) = submission.indexed_transparency {
                    ui.label(format!(
                        "Indexed transparency  {}",
                        crate::editor::lighting::transparency_label(mode)
                    ));
                }
                if submission.weighted_attachment_bytes != 0 {
                    let mib = submission.weighted_attachment_bytes as f64 / (1024.0 * 1024.0);
                    ui.label(format!("Weighted attachments  {mib:.2} MiB"));
                }
                if let Some(count) = submission.local_lights {
                    ui.label(format!("Local lights  {count}"));
                    ui.label(format!("Shadow cascades  {}", submission.shadow_cascades));
                    if submission.local_shadow_faces != 0 {
                        ui.label(format!(
                            "Local shadow faces  {}",
                            submission.local_shadow_faces
                        ));
                    }
                    if let Some(count) = submission.indexed_shadow_instances {
                        ui.label(format!(
                            "Indexed caster instances across shadow tiles  {count}"
                        ));
                    }
                    ui.label(if submission.fog_active {
                        "Distance fog on"
                    } else {
                        "Distance fog off"
                    });
                    ui.label(if submission.height_fog_active {
                        "Height fog on"
                    } else {
                        "Height fog off"
                    });
                    if submission.bloom_active {
                        ui.label("Bloom on");
                    }
                    if submission.grade_active {
                        ui.label("Color grade on");
                    }
                    if submission.ao_active {
                        ui.label("Ambient occlusion on");
                    }
                }
                ui.label(format!(
                    "Submitted vertices  {}",
                    count_text(submission.vertices)
                ));
                if let Some(candidates) = submission.visibility_candidates {
                    ui.label(format!("Visibility candidates  {candidates}"));
                }
                if submission.gpu_visibility {
                    ui.label(format!(
                        "GPU frustum survivors  {}",
                        count_text(submission.gpu_visible_instances.map(|count| count as usize))
                    ));
                }
                ui.label("Pass order");
                for pass in submission.passes.iter() {
                    ui.label(*pass);
                }
            });

            ui.collapsing("Resources", |ui| {
                if let Some(resources) = resources() {
                    show_resources(ui, resources);
                } else {
                    ui.weak("Viewport resources unavailable");
                }
            });

            self.show_gpu_memory(ui, capture_gpu_memory);

            egui::CollapsingHeader::new(format!("Frame samples ({})", self.samples.len()))
                .id_salt("sample-history-header")
                .show(ui, |ui| {
                    let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
                    egui::ScrollArea::vertical()
                        .id_salt("sample-history")
                        .max_height(240.0)
                        .show_rows(ui, row_height, self.samples.len(), |ui, rows| {
                            for offset in rows {
                                let sample = &self.samples[self.samples.len() - 1 - offset];
                                let cpu = duration_text(sample.viewport_cpu_ns as f64, 1e6, "ms");
                                let gpu = sample.gpu_viewport_ns.map_or_else(
                                    || "—".to_owned(),
                                    |ns| duration_text(ns, 1e3, "µs"),
                                );
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!(
                                            "#{:<4} {} · Tick {} · CPU {cpu} · GPU {gpu}",
                                            sample.id, sample.scene, sample.tick,
                                        ))
                                        .monospace(),
                                    )
                                    .truncate(),
                                );
                            }
                        });
                });
        });
        (overlay != collider_overlay).then_some(overlay)
    }

    pub(in crate::editor) fn show_logs(&self, ui: &mut egui::Ui) {
        if self.logs.is_empty() {
            ui.weak("No editor messages");
            return;
        }
        let row_height = ui.text_style_height(&egui::TextStyle::Body);
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .show_rows(ui, row_height, self.logs.len(), |ui, rows| {
                for index in rows {
                    let log = &self.logs[index];
                    let label = match log.level {
                        LogLevel::Status => egui::RichText::new(&log.message),
                        LogLevel::Error => {
                            egui::RichText::new(&log.message).color(crate::editor::ERROR)
                        }
                    };
                    ui.add(
                        egui::Label::new(label)
                            .truncate()
                            .show_tooltip_when_elided(false),
                    )
                    .on_hover_ui(|ui| {
                        ui.label(&log.message);
                        if log.truncated {
                            ui.weak("Message truncated");
                        }
                    });
                }
            });
    }
}

fn show_resources(ui: &mut egui::Ui, resources: Resources) {
    ui.label(resources.adapter);
    ui.label(format!(
        "Viewport target  {} × {}",
        resources.viewport_width, resources.viewport_height,
    ));
    ui.label(format!("Anti-aliasing  {}", resources.anti_aliasing));
    ui.label(format!(
        "Cached viewport textures  {}",
        resources.cached_viewport_textures
    ));
    match resources.scene_assets {
        Some(assets) if assets.is_empty() => {
            ui.label("Scene assets  0");
        }
        Some(assets) => {
            ui.label(format!("Scene assets  {}", assets.len()));
            for asset in assets {
                ui.add(egui::Label::new(&asset).truncate())
                    .on_hover_text(asset);
            }
        }
        None => {
            ui.weak("Scene assets unavailable");
        }
    }
}

fn count_text(count: Option<usize>) -> String {
    count.map_or_else(|| "Unavailable".to_owned(), |count| count.to_string())
}

fn duration_text(ns: f64, scale: f64, unit: &str) -> String {
    format!("{:.3} {unit}", ns / scale)
}

fn percentile_text(percentiles: Option<&Percentiles>, scale: f64, unit: &str) -> String {
    percentiles.map_or_else(
        || "No samples".to_owned(),
        |stats| {
            format!(
                "p50 {} · p95 {} · p99 {} (n={})",
                duration_text(stats.p50, scale, unit),
                duration_text(stats.p95, scale, unit),
                duration_text(stats.p99, scale, unit),
                stats.count,
            )
        },
    )
}
