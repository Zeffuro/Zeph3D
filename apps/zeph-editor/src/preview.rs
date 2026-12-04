use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use eframe::{egui, egui_wgpu, wgpu};
use serde::{Deserialize, Serialize};
use zeph_render::{
    EditorCamera, LightingOverrides, LightingView, MotionHistory, PreparedTextureBatch, Project,
    SceneEffects, SceneRenderer, SceneTextureCache,
};
use zeph_rhi::{
    AntiAliasing, Extent, Frame, HdrMotion, MotionVertex, TemporalInput, TextureFormat,
    TextureHandle, TextureUpload,
};
use zeph_rhi_wgpu::{ViewportGpuSample, ViewportSubmission, WgpuViewport};
use zeph_schedule::FIXED_HZ;
use zeph_ui::Layer;

mod monitor;
mod motion;
#[cfg(test)]
mod motion_tests;
mod startup;

pub(super) use monitor::{CAMERA_MONITOR_EXTENT, CameraMonitor};
pub(super) use motion::MotionReport;
pub(super) use startup::{PreparedPreview, ViewportDevice};

pub(super) const SIZE: Extent = Extent {
    width: 960,
    height: 600,
};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PreviewSettings {
    pub width: u32,
    pub height: u32,
    pub insets: [f32; 4],
    pub layer: Layer,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            width: SIZE.width,
            height: SIZE.height,
            insets: [0.0; 4],
            layer: Layer::Hud,
        }
    }
}

impl PreviewSettings {
    pub const MAX_DIMENSION: u32 = 4096;

    pub fn validate(self) -> Result<()> {
        ensure!(
            (1..=Self::MAX_DIMENSION).contains(&self.width)
                && (1..=Self::MAX_DIMENSION).contains(&self.height)
                && u64::from(self.width) * u64::from(self.height) <= 3840 * 2160,
            "preview resolution must fit 4096 pixels per axis and 8,294,400 pixels total"
        );
        let [left, top, right, bottom] = self.insets;
        ensure!(
            self.insets
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0)
                && left + right < self.width as f32
                && top + bottom < self.height as f32,
            "preview insets must be finite and nonnegative and leave a positive safe area"
        );
        Ok(())
    }

    pub fn extent(self) -> Extent {
        Extent {
            width: self.width,
            height: self.height,
        }
    }

    pub fn dimensions(self) -> [f32; 2] {
        [self.width as f32, self.height as f32]
    }

    fn menu_preview(self) -> (Layer, [f32; 4]) {
        (self.layer, self.insets)
    }
}

pub(super) type Preview = ScenePreview<ViewportTarget>;

pub(super) struct ViewportTarget {
    registration: Option<TextureRegistration>,
    viewport: WgpuViewport,
    requested_aa: AntiAliasing,
    sample: Option<u64>,
    submission: Option<ViewportSubmission>,
}

struct TextureRegistration {
    renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
    id: egui::TextureId,
}

impl Drop for TextureRegistration {
    fn drop(&mut self) {
        self.renderer.write().free_texture(&self.id);
    }
}

impl ViewportTarget {
    fn new(
        state: &egui_wgpu::RenderState,
        requested_aa: AntiAliasing,
        extent: Extent,
    ) -> Result<Self> {
        let viewport = WgpuViewport::new_with_anti_aliasing(
            &state.adapter,
            &state.device,
            &state.queue,
            extent,
            requested_aa,
        )?;
        let mut target = Self::unbound(viewport, requested_aa);
        target.bind(state);
        Ok(target)
    }

    fn unbound(viewport: WgpuViewport, requested_aa: AntiAliasing) -> Self {
        Self {
            viewport,
            requested_aa,
            registration: None,
            sample: None,
            submission: None,
        }
    }

    fn bind(&mut self, state: &egui_wgpu::RenderState) {
        let id = state.renderer.write().register_native_texture(
            &state.device,
            self.viewport.display_view(),
            wgpu::FilterMode::Linear,
        );
        self.registration = Some(TextureRegistration {
            renderer: Arc::clone(&state.renderer),
            id,
        });
    }

    fn registration(&self) -> &TextureRegistration {
        self.registration
            .as_ref()
            .expect("display viewport is registered")
    }
}

impl ScenePreview<ViewportTarget> {
    pub fn invalidate_cooked_assets(&mut self) -> Result<()> {
        self.scene = None;
        self.reset_motion_history();
        self.textures
            .drain()
            .try_for_each(|handle| self.target.viewport.unload_texture(handle))
    }

    pub fn for_egui(
        state: &egui_wgpu::RenderState,
        requested_aa: AntiAliasing,
        extent: Extent,
    ) -> Result<Self> {
        Ok(Self::new(ViewportTarget::new(state, requested_aa, extent)?))
    }

    pub fn set_anti_aliasing(
        &mut self,
        state: &egui_wgpu::RenderState,
        requested_aa: AntiAliasing,
    ) -> Result<()> {
        if self.target.requested_aa != requested_aa {
            self.target = ViewportTarget::new(state, requested_aa, self.extent())?;
            self.textures = SceneTextureCache::default();
            self.reset_motion_history();
        }
        Ok(())
    }

    pub fn anti_aliasing(&self) -> AntiAliasing {
        self.target.viewport.anti_aliasing()
    }

    pub fn set_ascii_source(&mut self, source: Option<zeph_rhi::ascii::Source>) -> Result<()> {
        self.target.viewport.set_ascii_source(source)
    }

    pub fn texture_id(&self) -> egui::TextureId {
        self.target.registration().id
    }

    pub fn extent(&self) -> Extent {
        self.target.viewport.extent()
    }

    pub fn set_extents(
        &mut self,
        state: &egui_wgpu::RenderState,
        render: Extent,
        logical: Extent,
    ) -> Result<()> {
        let resized = self.target.viewport.resize(render)?;
        if resized {
            let registration = self.target.registration();
            registration
                .renderer
                .write()
                .update_egui_texture_from_wgpu_texture(
                    &state.device,
                    self.target.viewport.display_view(),
                    wgpu::FilterMode::Linear,
                    registration.id,
                );
        }
        if resized || self.logical_extent != logical {
            self.logical_extent = logical;
            self.reset_motion_history();
        }
        Ok(())
    }

    pub fn adapter_name(&self) -> &str {
        self.target.viewport.adapter_name()
    }

    pub fn max_sampler_anisotropy(&self) -> u16 {
        self.target.viewport.max_sampler_anisotropy()
    }

    pub fn authored_pick_frame(&self) -> Option<zeph_render::AuthoredPickFrame<'_>> {
        self.scene
            .as_ref()?
            .authored_pick_frame(self.logical_extent)
    }

    pub fn terrain_hit(&self, cursor: [f64; 2]) -> Option<[f32; 3]> {
        self.scene
            .as_ref()?
            .terrain_hit(self.logical_extent, cursor)
    }

    pub fn set_collider_view(&mut self, enabled: bool) {
        if let Some(scene) = &mut self.scene {
            scene.set_collider_debug(enabled);
        }
    }

    pub fn capture_viewport_projection(&mut self, enabled: bool) {
        if let Some(scene) = &mut self.scene {
            scene.capture_viewport_projection(enabled);
        }
    }

    pub fn captured_viewport_projection(&self) -> Option<zeph_render::ViewportProjection> {
        self.scene.as_ref()?.captured_viewport_projection()
    }

    pub fn prepare_sample(&mut self, id: Option<u64>) {
        self.target.sample = id;
        self.target.submission = None;
    }

    pub fn take_submission(&mut self) -> Option<ViewportSubmission> {
        self.target.submission.take()
    }

    pub fn gpu_timestamps_supported(&self) -> bool {
        self.target.viewport.gpu_diagnostics_supported()
    }

    pub fn gpu_sample_pending(&self) -> bool {
        self.target.viewport.diagnostics_pending()
    }

    pub fn poll_gpu_sample(&mut self) -> Result<Option<ViewportGpuSample>> {
        self.target.viewport.poll_gpu_diagnostics()
    }

    pub fn cancel_gpu_sample(&mut self) {
        self.target.viewport.cancel_diagnostics();
    }

    pub fn cached_textures(&self) -> usize {
        self.textures.resident_count()
    }
}

pub(super) trait PreviewTarget {
    type Output;

    fn extent(&self) -> Extent {
        SIZE
    }

    fn draw(&mut self, frame: Frame<'_>) -> Result<Self::Output>;
    fn draw_motion(
        &mut self,
        _vertices: &[MotionVertex],
        _continuous: bool,
    ) -> Result<Option<Self::Output>> {
        Ok(None)
    }
    fn draw_ldr_motion_debug(
        &mut self,
        _frame: Frame<'_>,
        _vertices: &[MotionVertex],
        _continuous: bool,
    ) -> Result<Option<(Self::Output, bool)>> {
        Ok(None)
    }
    fn draw_hdr_motion_debug(
        &mut self,
        _frame: Frame<'_>,
        _motion: Option<HdrMotion<'_>>,
        _continuous: bool,
    ) -> Result<Option<(Self::Output, bool)>> {
        Ok(None)
    }
    fn draw_temporal(
        &mut self,
        _frame: Frame<'_>,
        _input: TemporalInput<'_>,
        _continuous: bool,
    ) -> Result<Option<(Self::Output, u8)>> {
        Ok(None)
    }
    fn clear_motion(&mut self) {}
    fn supports_texture_format(&self, format: TextureFormat) -> bool;
    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>>;
    fn unload_material_atlas(&mut self, _texture: TextureHandle) -> Result<()> {
        Ok(())
    }
}

impl PreviewTarget for ViewportTarget {
    type Output = ();

    fn extent(&self) -> Extent {
        self.viewport.extent()
    }

    fn draw(&mut self, frame: Frame<'_>) -> Result<()> {
        if let Some(id) = self.sample.take() {
            self.submission = Some(self.viewport.draw_with_diagnostics(frame, id)?);
            return Ok(());
        }
        self.viewport.draw(frame)
    }

    fn draw_motion(&mut self, vertices: &[MotionVertex], continuous: bool) -> Result<Option<()>> {
        if let Some(submission) =
            self.viewport
                .draw_motion_debug_with_diagnostics(vertices, continuous, self.sample)?
        {
            self.submission = self.sample.map(|_| submission);
            self.sample = None;
            Ok(Some(()))
        } else {
            Ok(None)
        }
    }

    fn draw_ldr_motion_debug(
        &mut self,
        frame: Frame<'_>,
        vertices: &[MotionVertex],
        continuous: bool,
    ) -> Result<Option<((), bool)>> {
        let Some(report) = self.viewport.draw_ldr_motion_debug_with_diagnostics(
            frame,
            vertices,
            continuous,
            self.sample,
        )?
        else {
            return Ok(None);
        };
        self.sample = None;
        self.submission = report.diagnostics;
        Ok(Some(((), report.samples > 1)))
    }

    fn draw_hdr_motion_debug(
        &mut self,
        frame: Frame<'_>,
        motion: Option<HdrMotion<'_>>,
        continuous: bool,
    ) -> Result<Option<((), bool)>> {
        let Some(report) = self.viewport.draw_hdr_motion_debug_with_diagnostics(
            frame,
            motion,
            continuous,
            self.sample,
        )?
        else {
            return Ok(None);
        };
        self.sample = None;
        self.submission = report.diagnostics;
        Ok(Some(((), report.samples > 1)))
    }

    fn draw_temporal(
        &mut self,
        frame: Frame<'_>,
        input: TemporalInput<'_>,
        continuous: bool,
    ) -> Result<Option<((), u8)>> {
        let report = match input {
            TemporalInput::Clip(vertices) => {
                self.viewport
                    .draw_temporal(frame, vertices, continuous, self.sample)
            }
            TemporalInput::Hdr(motion) => {
                self.viewport
                    .draw_temporal_hdr_motion(frame, motion, continuous, self.sample)
            }
        }?;
        let Some(report) = report else {
            return Ok(None);
        };
        self.sample = None;
        self.submission = report.diagnostics;
        Ok(Some(((), report.samples)))
    }

    fn clear_motion(&mut self) {
        self.viewport.clear_motion();
        self.viewport.clear_temporal();
    }

    fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.viewport.supports_texture_format(format)
    }

    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        self.viewport.upload_textures(uploads)
    }

    fn unload_material_atlas(&mut self, texture: TextureHandle) -> Result<()> {
        self.viewport.unload_texture(texture)
    }
}

pub(super) struct ScenePreview<T> {
    target: T,
    logical_extent: Extent,
    textures: SceneTextureCache,
    scene: Option<SceneRenderer>,
    tick: u32,
    motion: Option<Box<MotionPreview>>,
}

impl<T> ScenePreview<T> {
    fn map_target<U>(self, replace: impl FnOnce(T) -> U) -> ScenePreview<U> {
        let Self {
            target,
            logical_extent,
            textures,
            scene,
            tick,
            motion,
        } = self;
        ScenePreview {
            target: replace(target),
            logical_extent,
            textures,
            scene,
            tick,
            motion,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MotionMode {
    Vectors,
    Temporal,
}

struct MotionPreview {
    mode: MotionMode,
    history: MotionHistory,
    report: Option<MotionReport>,
    temporal_samples: Option<u8>,
}

struct PoseSample<'a> {
    time: Duration,
    camera: Option<&'a EditorCamera>,
    extent: Extent,
    reuse: bool,
}

impl<T: PreviewTarget> ScenePreview<T> {
    fn new(target: T) -> Self {
        Self {
            logical_extent: target.extent(),
            target,
            textures: SceneTextureCache::default(),
            scene: None,
            tick: 0,
            motion: None,
        }
    }

    pub fn set_motion_mode(&mut self, mode: Option<MotionMode>) {
        if self.motion.as_ref().map(|motion| motion.mode) == mode {
            return;
        }
        if self.motion.is_some() {
            self.target.clear_motion();
        }
        self.motion = mode.map(|mode| {
            Box::new(MotionPreview {
                mode,
                history: MotionHistory::default(),
                report: None,
                temporal_samples: None,
            })
        });
    }

    pub fn reset_motion_history(&mut self) {
        if let Some(motion) = &mut self.motion {
            motion.history.invalidate();
            motion.report = None;
            motion.temporal_samples = None;
        }
    }

    pub fn motion_report(&self) -> Option<MotionReport> {
        self.motion.as_ref()?.report
    }

    pub fn temporal_samples(&self) -> Option<u8> {
        self.motion.as_ref()?.temporal_samples
    }

    pub fn select(&mut self, project: &Project, index: usize) -> Result<()> {
        self.scene = Some(SceneRenderer::authored(project, index)?);
        self.tick = 0;
        self.reset_motion_history();
        Ok(())
    }

    pub fn rebuild(&mut self, project: &Project, index: usize) -> Result<()> {
        #[cfg(all(test, feature = "profile-spans"))]
        zeph_profile::scope!("Editor rebuild preview scene");
        let mut scene = match &self.scene {
            Some(previous) => previous.rebuild_authored(project, index)?,
            None => SceneRenderer::authored(project, index)?,
        };
        let definition = &project.scenes[index];
        if definition.entities().is_none()
            && (!definition.is_lighting() || definition.animation_playback().is_some())
        {
            // Stateful scenes need each fixed update to recover their current pose.
            for tick in 0..self.tick {
                scene.frame_at_current_pose(project, Extent::default(), tick_time(tick))?;
            }
        }
        if let (Some(motion), Some(previous)) = (&mut self.motion, &self.scene) {
            previous.remap_authored_motion_history(&scene, &mut motion.history);
            motion.report = None;
            motion.temporal_samples = None;
        }
        self.scene = Some(scene);
        Ok(())
    }

    pub fn update_indexed_deformation(&mut self, project: &Project, finish: bool) -> bool {
        let Some(scene) = self.scene.as_mut() else {
            return false;
        };
        let updated = scene.update_indexed_deformation(project).unwrap_or(false);
        if finish || !updated {
            scene.end_indexed_deformation();
        }
        if updated {
            self.reset_motion_history();
        }
        updated
    }

    pub fn update_indexed_translation(&mut self, project: &Project, finish: bool) -> Result<()> {
        let scene = self.scene.as_mut().context("No scene preview")?;
        let lighting_changed = if finish {
            scene.finish_indexed_translation(project)?
        } else {
            scene.update_indexed_translation(project)?
        };
        if lighting_changed {
            self.reset_motion_history();
        }
        Ok(())
    }

    pub fn preview_entities(
        &mut self,
        project: &Project,
        index: usize,
        entities: &zeph_render::EntityScene,
        reset_tick: bool,
    ) -> Result<()> {
        self.scene = Some(SceneRenderer::preview_entities(project, index, entities)?);
        self.reset_motion_history();
        if reset_tick {
            self.tick = 0;
        }
        Ok(())
    }

    pub fn set_ui_preview(
        &mut self,
        settings: Option<PreviewSettings>,
        initial_section_states: bool,
        scroll: Option<zeph_ui::PreviewScrollState>,
    ) -> Result<()> {
        let menu = self.scene.as_mut().and_then(SceneRenderer::menu_mut);
        if let Some(settings) = settings {
            settings.validate()?;
            let menu = menu.context("scene has no runtime UI")?;
            menu.set_preview_expanded_sections(!initial_section_states);
            menu.set_preview(Some(settings.menu_preview()));
            menu.set_preview_scroll(scroll.unwrap_or_default());
        } else if let Some(menu) = menu {
            menu.set_preview(None);
        }
        Ok(())
    }

    pub fn set_graphics_preview(&mut self, settings: zeph_render::settings::ResolvedSettings) {
        if self
            .scene
            .as_mut()
            .is_some_and(|scene| scene.apply_runtime_effects(settings))
        {
            self.reset_motion_history();
        }
    }

    pub fn set_lighting_view(&mut self, view: LightingView) -> Result<()> {
        self.scene
            .as_mut()
            .context("no preview scene")?
            .configure_lighting(LightingOverrides {
                view: Some(view),
                ..Default::default()
            })
    }

    pub fn set_scene_effects(&mut self, authored: SceneEffects, draft: SceneEffects) {
        if self
            .scene
            .as_mut()
            .is_some_and(|scene| scene.set_effect_preview(authored, draft))
        {
            self.reset_motion_history();
        }
    }

    pub fn step(&mut self) -> Result<()> {
        self.tick = self
            .tick
            .checked_add(1)
            .context("preview tick limit reached")?;
        Ok(())
    }

    pub fn render(&mut self, project: &Project, index: usize) -> Result<T::Output> {
        self.render_with_camera(project, index, None)
    }

    pub fn render_with_camera(
        &mut self,
        project: &Project,
        index: usize,
        camera: Option<&EditorCamera>,
    ) -> Result<T::Output> {
        self.render_editor_pose(project, index, camera, false)
    }

    pub fn sample_editor_pose(&mut self) -> Result<()> {
        self.scene
            .as_mut()
            .context("no preview scene")?
            .sample_current_pose(tick_time(self.tick))
    }

    pub fn render_editor_pose(
        &mut self,
        project: &Project,
        index: usize,
        camera: Option<&EditorCamera>,
        reuse: bool,
    ) -> Result<T::Output> {
        let scene = self.scene.as_mut().context("no preview scene")?;
        Self::render_sample(
            &mut self.target,
            &mut self.textures,
            self.motion.as_deref_mut(),
            scene,
            project,
            index,
            PoseSample {
                time: tick_time(self.tick),
                camera,
                extent: self.logical_extent,
                reuse,
            },
        )
    }

    pub fn tick(&self) -> u32 {
        self.tick
    }

    pub fn scene_renderer(&self) -> Option<&SceneRenderer> {
        self.scene.as_ref()
    }

    pub fn scene_renderer_mut(&mut self) -> Option<&mut SceneRenderer> {
        self.scene.as_mut()
    }

    pub fn render_play(
        &mut self,
        project: &Project,
        index: usize,
        scene: &mut SceneRenderer,
        tick: u32,
    ) -> Result<T::Output> {
        Self::render_sample(
            &mut self.target,
            &mut self.textures,
            self.motion.as_deref_mut(),
            scene,
            project,
            index,
            PoseSample {
                time: tick_time(tick),
                camera: None,
                extent: self.logical_extent,
                reuse: false,
            },
        )
    }

    fn render_sample(
        target: &mut T,
        textures: &mut SceneTextureCache,
        motion: Option<&mut MotionPreview>,
        scene: &mut SceneRenderer,
        project: &Project,
        index: usize,
        sample: PoseSample<'_>,
    ) -> Result<T::Output> {
        #[cfg(all(test, feature = "profile-spans"))]
        zeph_profile::scope!("Editor render preview sample");
        scene.prepare_textures_batched(project, textures, |sources| {
            let prepared = PreparedTextureBatch::new(sources, false, |format| {
                target.supports_texture_format(format)
            })?;
            target.upload_textures(&prepared.uploads())
        })?;
        for atlas in textures.drain_retired_material_atlases() {
            target.unload_material_atlas(atlas)?;
        }
        let extent = sample.extent;
        let sprite = project.scenes[index].texture_id();
        let frame = if let Some(motion) = motion {
            let previous_report = motion.report.take();
            let previous_temporal = motion.temporal_samples.take().is_some();
            let (frame, vectors) = if sample.reuse {
                scene.frame_from_sampled_pose_with_motion(
                    project,
                    extent,
                    sample.time,
                    sample.camera,
                    &mut motion.history,
                )
            } else {
                scene.frame_at_current_pose_with_motion(
                    project,
                    extent,
                    sample.time,
                    sample.camera,
                    &mut motion.history,
                )
            }?;
            if motion.mode == MotionMode::Temporal {
                let (output, samples) = frame.with_textures(textures, sprite, |frame| {
                    let input = if let Some((hdr, continuous)) = vectors
                        .as_ref()
                        .and_then(|vectors| vectors.hdr.map(|hdr| (hdr, vectors.continuous)))
                    {
                        Some((TemporalInput::Hdr(hdr), continuous))
                    } else if let Some(vectors) = &vectors {
                        Some((TemporalInput::Clip(vectors.vertices), vectors.continuous))
                    } else {
                        (frame.visibility.is_some() || frame.lighting.is_some())
                            .then_some((TemporalInput::Clip(&[]), previous_temporal))
                    };
                    if let Some((input, continuous)) = input
                        && let Some((output, samples)) =
                            target.draw_temporal(frame, input, continuous)?
                    {
                        Ok((output, Some(samples)))
                    } else {
                        Ok((target.draw(frame)?, None))
                    }
                })?;
                motion.temporal_samples = samples;
                if samples.is_some() && vectors.is_some() {
                    motion.history.commit();
                } else {
                    motion.history.invalidate();
                }
                return Ok(output);
            }
            if let Some(vectors) = &vectors
                && vectors.diagnostic_compatible
                && let Some(output) = target.draw_motion(vectors.vertices, vectors.continuous)?
            {
                motion.report = Some(MotionReport::clip(vectors));
                motion.history.commit();
                return Ok(output);
            }
            let result = frame.with_textures(textures, sprite, |frame| {
                if let Some((output, report)) =
                    motion::draw(target, frame, vectors.as_ref(), previous_report)?
                {
                    return Ok((output, Some(report)));
                }
                Ok((target.draw(frame)?, None))
            });
            if result.as_ref().is_ok_and(|(_, report)| report.is_some()) && vectors.is_some() {
                motion.history.commit();
            } else {
                motion.history.invalidate();
            }
            let (output, report) = result?;
            motion.report = report;
            return Ok(output);
        } else if sample.reuse {
            scene.frame_from_sampled_pose(project, extent, sample.time, sample.camera)?
        } else if let Some(camera) = sample.camera {
            scene.frame_at_current_pose_with_camera(project, extent, sample.time, camera)?
        } else {
            scene.frame_at_current_pose(project, extent, sample.time)?
        };
        frame.with_textures(textures, sprite, |frame| target.draw(frame))
    }
}

pub(super) fn tick_time(tick: u32) -> Duration {
    let nanos = (u64::from(tick) * 1_000_000_000).div_ceil(u64::from(FIXED_HZ));
    Duration::from_nanos(nanos)
}

#[cfg(test)]
mod tests;
