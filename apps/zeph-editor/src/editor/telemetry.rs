use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use eframe::egui;
use serde_json::Value;
use zeph_render::editing::EditSession;

use super::{
    Editor,
    profiler::{Availability, GpuMemorySample, Resources, Sample, Submission},
};
use crate::preview::Preview;

impl Editor {
    pub(super) fn set_collider_view(&mut self, enabled: bool) -> Result<()> {
        ensure!(
            !enabled || self.physics_scene(),
            "The active scene has no collider view"
        );
        if enabled != self.collider_view {
            self.collider_view = enabled;
            if let Some(session) = &mut self.play.session {
                session.renderer.set_collider_debug(enabled);
            }
            self.preview_pending = true;
        }
        Ok(())
    }

    pub(super) fn physics_scene(&self) -> bool {
        let project = self.session.project();
        project
            .scene_index(Some(&self.selected))
            .is_ok_and(|index| project.scenes[index].is_physics())
    }

    fn telemetry_availability(&self) -> Availability {
        Availability {
            gpu_timestamps: self
                .preview
                .as_ref()
                .is_some_and(Preview::gpu_timestamps_supported),
            collider_overlay: self.physics_scene(),
        }
    }

    pub(super) fn inspect_profiler(&self, limit: usize) -> Result<Value> {
        let inventory = resources(self.preview.as_ref(), &self.session, &self.selected);
        let availability = self.telemetry_availability();
        Ok(serde_json::to_value(self.profiler.inspect(
            limit,
            availability,
            inventory,
            self.collider_view && availability.collider_overlay,
        ))?)
    }

    pub(super) fn inspect_gpu_memory(&mut self) -> Result<Value> {
        self.profiler.gpu_memory = self.render_state.as_ref().map(GpuMemorySample::capture);
        Ok(serde_json::to_value(&self.profiler.gpu_memory)?)
    }

    pub(super) fn profiler_panel(&mut self, ui: &mut egui::Ui) {
        let availability = self.telemetry_availability();
        let preview = self.preview.as_ref();
        let session = &self.session;
        let scene = &self.selected;
        if let Some(enabled) = self.profiler.show(
            ui,
            availability,
            || resources(preview, session, scene),
            self.render_state
                .as_ref()
                .map(|state| move || GpuMemorySample::capture(state)),
            self.collider_view && availability.collider_overlay,
        ) && let Err(error) = self.set_collider_view(enabled)
        {
            self.error = Some(format!("Collider view: {error:#}"));
        }
    }

    pub(super) fn sync_profiler_visibility(&mut self, visible: bool) -> bool {
        let was_active = self.profiler.active();
        self.profiler.set_active(visible);
        let active = self.profiler.active();
        if active == was_active {
            return false;
        }
        if active {
            self.preview_pending = true;
        } else if let Some(preview) = &mut self.preview {
            preview.cancel_gpu_sample();
        }
        true
    }

    pub(super) fn poll_profiler(&mut self, ctx: &egui::Context) {
        let Some(preview) = self
            .preview
            .as_mut()
            .filter(|preview| preview.gpu_sample_pending())
        else {
            return;
        };
        if !self.profiler.active() {
            preview.cancel_gpu_sample();
            return;
        }
        match preview.poll_gpu_sample() {
            Ok(Some(sample)) => {
                if let Some(ns) = sample.elapsed_ns {
                    self.profiler.apply_gpu(sample.id, ns);
                }
                if let Some(count) = sample.visible_instances {
                    self.profiler.apply_gpu_visibility(sample.id, count);
                }
            }
            Ok(None) if !preview.gpu_sample_pending() => self.preview_pending = true,
            Ok(None) => {}
            Err(error) => {
                self.error = Some(format!("Viewport GPU diagnostics: {error:#}"));
                preview.cancel_gpu_sample();
            }
        }
        if preview.gpu_sample_pending() {
            ctx.request_repaint_after(Duration::from_millis(8));
        }
    }

    pub(super) fn record_viewport_sample(&mut self, id: u64, elapsed: Duration) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        let Some(submission) = preview.take_submission() else {
            return;
        };
        self.profiler.record_viewport_frame(Instant::now());
        let tick = self
            .play
            .session
            .as_ref()
            .map_or_else(|| preview.tick(), |session| session.tick);
        let renderer = if let Some(session) = &self.play.session {
            Some(&session.renderer)
        } else {
            preview.scene_renderer()
        };
        self.profiler.record(Sample {
            id,
            viewport_cpu_ns: elapsed.as_nanos().try_into().unwrap_or(u64::MAX),
            gpu_viewport_ns: None,
            tick,
            scene: self.play.session.as_ref().map_or_else(
                || self.selected.clone(),
                |session| self.session.project().scenes[session.scene].id.clone(),
            ),
            graph: submission.graph,
            submission: Submission {
                draw_calls: submission.draw_calls,
                vertices: submission.vertices,
                visibility_candidates: submission.visibility_candidates,
                indexed_visibility: submission.indexed_visibility,
                authored_batching: renderer.and_then(zeph_render::SceneRenderer::authored_batching),
                gpu_visibility: submission.gpu_visibility,
                gpu_visibility_sampled: submission.gpu_visibility_sampled,
                gpu_visible_instances: None,
                textured_draw_calls: submission.textured_draw_calls,
                masked_draw_calls: submission.masked_draw_calls,
                alpha_coverage_draw_calls: submission.alpha_coverage_draw_calls,
                blended_draw_calls: submission.blended_draw_calls,
                local_lights: submission.local_lights,
                shadow_cascades: submission.shadow_cascades,
                local_shadow_faces: submission.local_shadow_faces,
                indexed_shadow_instances: submission.indexed_shadow_instances,
                indexed_blend_instances: submission.indexed_blend_instances,
                indexed_transparency: submission.indexed_transparency.map(Into::into),
                weighted_attachment_bytes: submission.weighted_attachment_bytes,
                fog_active: submission.fog_active,
                height_fog_active: submission.height_fog_active,
                bloom_active: submission.bloom_active,
                grade_active: submission.grade_active,
                ao_active: submission.ao_active,
                passes: if submission.motion_vectors {
                    submission
                        .graph
                        .into_iter()
                        .flat_map(|graph| graph.passes())
                        .map(|pass| pass.name())
                        .collect::<Vec<_>>()
                        .into()
                } else if submission.ascii_glyphs {
                    submission
                        .passes
                        .iter()
                        .copied()
                        .chain(["ASCII glyph resolve"])
                        .collect::<Vec<_>>()
                        .into()
                } else {
                    submission.passes.into()
                },
                gpu_sampled: submission.gpu_sampled,
            },
        });
    }
}

fn resources(preview: Option<&Preview>, session: &EditSession, scene: &str) -> Option<Resources> {
    let preview = preview?;
    let scene_assets = session.inspect_scene(scene).ok().map(|inspection| {
        inspection
            .assets
            .into_iter()
            .map(|asset| asset.as_str().to_owned())
            .collect()
    });
    Some(Resources {
        adapter: preview.adapter_name().to_owned(),
        viewport_width: preview.extent().width,
        viewport_height: preview.extent().height,
        anti_aliasing: if preview.temporal_samples().is_some() {
            "taa"
        } else {
            preview.anti_aliasing().as_str()
        },
        cached_viewport_textures: preview.cached_textures(),
        scene_assets,
    })
}
