use eframe::egui;

use super::{Availability, GpuMemorySample, Profiler, Resources};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Page {
    Overview,
    RenderGraph,
    Resources,
    Samples,
}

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

        ui.horizontal_wrapped(|ui| {
            let fps = if let Some((fps, expires)) = self.viewport_fps(std::time::Instant::now()) {
                ui.ctx().request_repaint_after(expires);
                format!("Viewport FPS  {fps:.0}")
            } else {
                "Viewport FPS  —".to_owned()
            };
            ui.strong(fps).on_hover_text(
                "Rendered viewport frames per second. The editor redraws the scene on demand.",
            );
            ui.separator();
            for (page, label) in [
                (Page::Overview, "Overview"),
                (Page::RenderGraph, "Render Graph"),
                (Page::Resources, "Resources"),
                (Page::Samples, "Samples"),
            ] {
                ui.selectable_value(&mut self.page, page, label);
            }
            ui.separator();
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
        ui.separator();

        let compact = ui.available_height() < 190.0;
        let scroll = egui::ScrollArea::vertical().id_salt(("profiler", self.page));
        match self.page {
            Page::Overview => {
                scroll.show(ui, |ui| {
                    if let Some(id) = self.show_overview(ui, availability, compact) {
                        self.pin_sample(id);
                    }
                    self.frame_controls(ui);
                });
            }
            Page::RenderGraph => {
                scroll.show(ui, |ui| {
                    self.frame_controls(ui);
                    let label = if self.pinned.is_some() {
                        "Pinned submission"
                    } else {
                        "Latest submission"
                    };
                    ui.collapsing(label, |ui| self.show_submission(ui));
                    self.show_render_graph(ui);
                });
            }
            Page::Resources => {
                scroll.show(ui, |ui| {
                    if let Some(resources) = resources() {
                        show_resources(ui, resources);
                    } else {
                        ui.weak("Viewport resources unavailable");
                    }
                    ui.separator();
                    self.show_gpu_memory(ui, capture_gpu_memory);
                });
            }
            Page::Samples => self.show_samples(ui, scroll),
        }
        (overlay != collider_overlay).then_some(overlay)
    }

    pub(super) fn show_samples(&mut self, ui: &mut egui::Ui, scroll: egui::ScrollArea) {
        if self.samples.is_empty() {
            ui.weak("No frame samples");
            return;
        }
        self.frame_controls(ui);
        ui.weak(format!(
            "{} samples · newest first · select a frame to pin it",
            self.samples.len()
        ));
        let row_height = ui.spacing().interact_size.y.max(
            ui.text_style_height(&egui::TextStyle::Monospace) + 2.0 * ui.spacing().button_padding.y,
        );
        scroll.show_rows(ui, row_height, self.samples.len(), |ui, rows| {
            for offset in rows {
                let sample = &self.samples[self.samples.len() - 1 - offset];
                let cpu = duration_text(sample.viewport_cpu_ns as f64, 1e6, "ms");
                let gpu = sample
                    .gpu_viewport_ns
                    .map_or_else(|| "—".to_owned(), |ns| duration_text(ns, 1e3, "µs"));
                let text = format!("#{}  CPU {cpu}  GPU {gpu}", sample.id);
                let selected = self.pinned.as_ref().is_some_and(|p| p.id == sample.id);
                let id = sample.id;
                let response = ui
                    .add(
                        egui::Button::selectable(selected, egui::RichText::new(text).monospace())
                            .truncate(),
                    )
                    .on_hover_ui(|ui| {
                        ui.label(format!("{}, Tick {}", sample.scene, sample.tick));
                        ui.label(format!("CPU {cpu}, GPU {gpu}"));
                    });
                if super::selection::select_frame(&response) {
                    self.pin_sample(id);
                }
            }
        });
    }

    fn show_submission(&self, ui: &mut egui::Ui) {
        let Some(sample) = self.displayed_sample() else {
            ui.weak("No samples");
            return;
        };
        let submission = &sample.submission;
        ui.label(format!(
            "{}, Tick {}, Sample {}",
            sample.scene, sample.tick, sample.id
        ));
        if let Some(selection) = submission.authored_batching {
            ui.label(selection.label());
        }
        if let Some(indexed) = submission.indexed_visibility {
            ui.label(format!(
                "{} geometry groups, {} draw ranges, {}-bit indices",
                indexed.geometry_groups, indexed.draw_ranges, indexed.index_bits
            ));
            if let Some(reason) = indexed.cpu_fallback {
                ui.label("CPU visibility, Direct draws");
                ui.weak(reason.label());
                if let Some(visible) = indexed.cpu_visible_instances {
                    ui.label(format!("CPU visibility survivors  {visible}"));
                }
            } else {
                ui.label("GPU frustum culling, Indirect draws");
            }
            ui.label(format!(
                "Indexed mesh transfer  {} staged, {} copied on GPU",
                format_bytes(indexed.mesh_upload_bytes),
                format_bytes(indexed.mesh_copy_bytes),
            ));
            if let Some(shade) = indexed.hdr_camera_shade {
                ui.label("Indexed HDR camera shade");
                ui.label(format!(
                    "{} submitted ranges, {} CPU-known empty ranges, {} draw calls",
                    shade.submitted_ranges, shade.empty_ranges, shade.draw_calls,
                ));
                ui.label(format!(
                    "{} pipeline binds, {} material binds",
                    shade.pipeline_binds, shade.material_binds,
                ));
            }
        }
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

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub(super) fn duration_text(ns: f64, scale: f64, unit: &str) -> String {
    format!("{:.3} {unit}", ns / scale)
}
