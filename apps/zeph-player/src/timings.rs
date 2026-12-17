use std::{
    collections::BTreeSet,
    io::Write,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use zeph_render::{
    Project,
    settings::{Upscaling, WindowMode},
};
use zeph_rhi::{
    AntiAliasing, Extent, Frame, LIGHTING_PASSES, PresentedLightingTimings, ReflexMode,
};

use crate::args::{Args, Backend};

#[derive(Serialize)]
struct Sample {
    frame: usize,
    cpu_ns: u64,
    gpu_ns: f64,
    #[serde(flatten)]
    scopes: Scopes,
    present_complete_interval_ns: Option<u64>,
}

#[derive(Default, Serialize)]
pub(super) struct Scopes {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexed_visibility: Option<zeph_rhi::IndexedVisibility>,
    pub cpu_update_ns: Option<u64>,
    pub cpu_scene_prepare_ns: Option<u64>,
    pub cpu_renderer_prepare_ns: Option<u64>,
    pub gpu_viewport_ns: Option<f64>,
    pub gpu_lighting_pass_ns: Option<[f64; LIGHTING_PASSES]>,
    pub gpu_lighting_pass_active: Option<[bool; LIGHTING_PASSES]>,
    pub gpu_visibility_compute_ns: Option<f64>,
    pub gpu_visibility_draw_ns: Option<f64>,
    pub visibility_upload: Option<&'static str>,
    pub cpu_visibility_upload_ns: Option<u64>,
    pub cpu_surface_acquire_ns: Option<u64>,
    pub cpu_surface_encode_ns: Option<u64>,
    pub cpu_surface_submit_ns: Option<u64>,
    pub cpu_surface_present_ns: Option<u64>,
    pub cpu_encode_submit_ns: Option<u64>,
    pub cpu_timestamp_completion_ns: Option<u64>,
}

impl Scopes {
    pub fn record_lighting(&mut self, lighting: PresentedLightingTimings) {
        if let Some(cpu) = lighting.surface_cpu {
            self.cpu_renderer_prepare_ns = Some(cpu.prepare_ns);
            self.cpu_surface_acquire_ns = Some(cpu.acquire_ns);
            self.cpu_surface_encode_ns = Some(cpu.encode_ns);
            self.cpu_surface_submit_ns = Some(cpu.submit_ns);
            self.cpu_surface_present_ns = Some(cpu.present_ns);
            self.cpu_encode_submit_ns = Some(cpu.encode_ns.saturating_add(cpu.submit_ns));
            self.cpu_timestamp_completion_ns = Some(cpu.timestamp_completion_ns);
        }
        self.indexed_visibility = lighting.indexed_visibility;
        self.gpu_viewport_ns = lighting.viewport_ns;
        self.gpu_lighting_pass_ns = Some(lighting.lighting_pass_ns);
        self.gpu_lighting_pass_active = Some(lighting.lighting_pass_active);
        self.gpu_visibility_compute_ns = lighting.visibility_compute_ns;
    }

    pub fn scene(update: Duration, prepare: Duration, elapsed_update: Duration) -> Result<Self> {
        Ok(Self {
            cpu_update_ns: Some((update + elapsed_update).as_nanos().try_into()?),
            cpu_scene_prepare_ns: Some(
                prepare
                    .saturating_sub(elapsed_update)
                    .as_nanos()
                    .try_into()?,
            ),
            ..Self::default()
        })
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    Presented,
    PresentedAscii,
    Headless,
}

pub(super) struct Timings {
    view: Option<(Extent, AntiAliasing, Option<WindowMode>)>,
    samples: Vec<Sample>,
    previous_present: Option<Instant>,
    warmup_frames: u32,
    features: BTreeSet<&'static str>,
    upscaling: Option<Upscaling>,
    reflex: ReflexMode,
    generated_frames: Option<u64>,
}

pub(super) struct Run<'a> {
    pub args: &'a Args,
    pub project: &'a Project,
    pub scene: usize,
    pub adapter: &'a str,
    pub driver: Option<&'a str>,
    pub mode: Mode,
}

impl Timings {
    pub fn new(args: &Args) -> Self {
        let mut features = BTreeSet::new();
        if args.graphics.validation {
            features.insert("graphics_validation");
        }
        if args.texture_rgba8 {
            features.insert("force_rgba8_textures");
        }
        if args.ascii.is_some() {
            features.insert("ascii");
        }
        if args.stats {
            features.insert("stats_overlay_requested");
        }
        Self {
            view: None,
            samples: Vec::new(),
            previous_present: None,
            warmup_frames: args.warmup_frames,
            features,
            upscaling: None,
            reflex: ReflexMode::Off,
            generated_frames: None,
        }
    }

    pub fn set_reflex(&mut self, mode: ReflexMode) {
        self.reflex = mode;
    }

    pub fn set_generated_frames(&mut self, frames: u64) {
        self.generated_frames = Some(frames);
    }

    pub fn observe_upscaling(&mut self, upscaling: Upscaling) -> Result<()> {
        if self.samples.len() >= self.warmup_frames as usize {
            ensure!(
                *self.upscaling.get_or_insert(upscaling) == upscaling,
                "benchmark upscaling changed during sampling"
            );
        }
        Ok(())
    }

    pub fn observe_frame(&mut self, frame: Frame<'_>) {
        if self.samples.len() < self.warmup_frames as usize {
            return;
        }
        if let Some(visibility) = frame.visibility {
            self.features.insert("indexed_visibility");
            if let Some(instances) = visibility.resident_instances() {
                if instances.has_motion_slots() {
                    self.features.insert("indexed_instance_motion");
                }
                if instances.has_camera_distances() {
                    self.features.insert("foliage_distance_density");
                }
            }
        }
        if let Some(lighting) = frame.lighting {
            self.features.insert("hdr");
            for (enabled, name) in [
                (lighting.uses_ao(), "ssao"),
                (lighting.uses_screen_edges(), "screen_edges_requested"),
                (lighting.uses_bloom(), "bloom"),
                (lighting.uses_grade(), "color_grading"),
                (lighting.uses_height_fog(), "height_fog"),
                (
                    lighting.uniforms.fog.color_strength[3] > 0.0,
                    "distance_fog",
                ),
                (lighting.uses_local_shadows(), "local_shadows"),
                (lighting.uniforms.local_light_count[0] > 0, "local_lights"),
                (lighting.environment.is_some(), "imported_environment"),
            ] {
                if enabled {
                    self.features.insert(name);
                }
            }
        }
    }

    pub fn observe_ray_shadows(&mut self, active: bool) {
        if active && self.samples.len() >= self.warmup_frames as usize {
            self.features.insert("hybrid_ray_shadows");
        }
    }

    pub fn record(
        &mut self,
        extent: Extent,
        anti_aliasing: AntiAliasing,
        cpu: Duration,
        gpu: Option<f64>,
        scopes: Scopes,
        presented: Option<(Instant, WindowMode)>,
    ) -> Result<()> {
        let view = (extent, anti_aliasing, presented.map(|(_, mode)| mode));
        ensure!(
            self.view.get_or_insert(view) == &view,
            "benchmark extent, anti-aliasing or window mode changed during sampling"
        );
        let gpu_ns = gpu.context("missing GPU timestamp for a benchmark frame")?;
        ensure!(
            gpu_ns.is_finite() && gpu_ns >= 0.0,
            "invalid GPU timestamp in benchmark frame"
        );
        let presented_at = presented.map(|(at, _)| at);
        let present_complete_interval_ns = presented_at
            .zip(self.previous_present)
            .map(|(now, previous)| now.duration_since(previous).as_nanos().try_into())
            .transpose()?;
        self.previous_present = presented_at;
        self.samples.push(Sample {
            frame: self.samples.len(),
            cpu_ns: cpu.as_nanos().try_into()?,
            gpu_ns,
            scopes,
            present_complete_interval_ns,
        });
        Ok(())
    }

    pub fn write(&self, path: &Path, run: Run<'_>) -> Result<()> {
        let (extent, anti_aliasing, window_mode) =
            self.view.context("benchmark rendered no frames")?;
        #[derive(Serialize)]
        struct Build {
            profile: &'static str,
            rustc: &'static str,
            tracy: bool,
            git_revision: Option<&'static str>,
        }
        #[derive(Serialize)]
        struct Receipt<'a> {
            version: u32,
            adapter: &'a str,
            gpu_driver: Option<&'a str>,
            backend: &'a str,
            graphics_api: Option<&'a str>,
            build: Build,
            mode: Mode,
            #[serde(skip_serializing_if = "Option::is_none")]
            window_mode: Option<WindowMode>,
            anti_aliasing: &'static str,
            upscaling: &'static str,
            requested_upscaling: &'static str,
            reflex: &'static str,
            requested_reflex: &'static str,
            requested_frame_generation: bool,
            sdk_generated_frames: Option<u64>,
            gpu_scope: &'static str,
            gpu_viewport_scope: Option<&'static str>,
            width: u32,
            height: u32,
            project: &'a Path,
            project_title: &'a str,
            scene: &'a str,
            camera_path: Option<&'a Path>,
            #[serde(skip_serializing_if = "Option::is_none")]
            texture_mip_budget_mib: Option<u32>,
            warmup_frames: u32,
            measured_frames: usize,
            graphics_features: &'a BTreeSet<&'static str>,
            ray_shadows_requested: bool,
            visibility_upload_diagnostic: Option<&'static str>,
            requested_anti_aliasing: &'static str,
            gpu_lighting_pass_names: [&'static str; LIGHTING_PASSES],
            gpu_lighting_pass_scopes: Option<[&'static str; LIGHTING_PASSES]>,
            cpu_update_scope: &'static str,
            cpu_renderer_prepare_scope: Option<&'static str>,
            quantile_method: &'static str,
            summary: Summary,
            samples: &'a [Sample],
        }
        let measured = self
            .samples
            .get(self.warmup_frames as usize..)
            .filter(|samples| !samples.is_empty())
            .context("benchmark rendered no measured frames after warmup")?;
        let gpu_scope = if matches!(run.mode, Mode::PresentedAscii) {
            "GPU interval across ASCII frame commands"
        } else if anti_aliasing == AntiAliasing::Taa {
            "GPU interval across temporal frame commands"
        } else {
            "Sum of recorded GPU frame pass intervals"
        };
        let (backend, graphics_api) = match run.args.backend {
            Backend::Vulkan => ("vulkan", Some("vulkan")),
            Backend::Wgpu => (
                "wgpu",
                run.adapter
                    .strip_suffix(')')
                    .and_then(|adapter| adapter.rsplit_once(" ("))
                    .map(|(_, api)| api),
            ),
        };
        let scoped_lighting = matches!(run.args.backend, Backend::Wgpu)
            && measured
                .iter()
                .any(|sample| sample.scopes.gpu_lighting_pass_active.is_some());
        let receipt = Receipt {
            version: 1,
            adapter: run.adapter,
            gpu_driver: run.driver,
            backend,
            graphics_api,
            build: Build {
                profile: env!("ZEPH_PROFILE"),
                rustc: env!("ZEPH_RUSTC"),
                tracy: cfg!(feature = "tracy"),
                git_revision: option_env!("ZEPH_GIT_REVISION"),
            },
            mode: run.mode,
            window_mode,
            anti_aliasing: anti_aliasing.as_str(),
            upscaling: self.upscaling.unwrap_or_default().as_str(),
            requested_upscaling: run.args.upscaling().as_str(),
            reflex: self.reflex.as_str(),
            requested_reflex: run.args.reflex().as_str(),
            requested_frame_generation: run.args.frame_generation()
                == zeph_render::settings::FrameGeneration::On,
            sdk_generated_frames: self.generated_frames,
            gpu_scope,
            gpu_viewport_scope: measured
                .iter()
                .any(|sample| sample.scopes.gpu_viewport_ns.is_some())
                .then_some(match run.mode {
                    Mode::Headless => "wgpu scene GPU interval through offscreen output composition",
                    _ => "wgpu scene GPU interval through output composition, before the diagnostic overlay",
                }),
            width: extent.width,
            height: extent.height,
            project: &run.args.project,
            project_title: &run.project.title,
            scene: &run.project.scenes[run.scene].id,
            camera_path: run.args.camera_path.as_deref(),
            texture_mip_budget_mib: run.args.texture_mip_budget_mib,
            warmup_frames: self.warmup_frames,
            measured_frames: measured.len(),
            graphics_features: &self.features,
            ray_shadows_requested: run.args.ray_shadows,
            visibility_upload_diagnostic: run
                .args
                .visibility_upload_diagnostic
                .map(|force_dense| if force_dense { "dense" } else { "automatic" }),
            requested_anti_aliasing: run.args.graphics.anti_aliasing.as_str(),
            gpu_lighting_pass_names: [
                "directional_shadow",
                "shade",
                "tone_map",
                "bloom",
                "ao",
                "local_shadow",
            ],
            gpu_lighting_pass_scopes: scoped_lighting.then_some([
                "Directional shadow atlas rendering, including clears",
                if anti_aliasing == AntiAliasing::Taa {
                    "HDR shade and camera depth before temporal resolve and transparency composition"
                } else {
                    "HDR shade and camera depth, including weighted transparency when active"
                },
                if anti_aliasing == AntiAliasing::Fxaa {
                    "HDR tone map through FXAA"
                } else {
                    "HDR tone map and output"
                },
                "HDR bloom extraction",
                if self.features.contains("screen_edges_requested") {
                    "Visible HDR surface geometry and depth shared by Screen Edges and ambient occlusion"
                } else {
                    "Geometry and depth for ambient occlusion"
                },
                "Local shadow atlas update, including static depth restore when active",
            ]),
            cpu_update_scope: "Player update and scene scheduler advance, including scheduled ECS extraction",
            cpu_renderer_prepare_scope: match (&run.mode, run.args.backend) {
                (Mode::Headless | Mode::Presented, Backend::Wgpu) => {
                    Some("wgpu frame preparation before command encoding")
                }
                (Mode::Headless, Backend::Vulkan) => {
                    Some("Native Vulkan HDR lighting preparation before draw recording")
                }
                _ => None,
            },
            quantile_method: "nearest_rank",
            summary: Summary::new(measured),
            samples: &self.samples,
        };
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut file, &receipt)?;
        writeln!(file)?;
        file.persist_noclobber(path)
            .with_context(|| format!("save {}", path.display()))?;
        Ok(())
    }
}

#[derive(Serialize)]
struct Summary {
    cpu_ns: Option<Percentiles>,
    gpu_ns: Option<Percentiles>,
    gpu_viewport_ns: Option<Percentiles>,
    gpu_lighting_pass_ns: [Option<Percentiles>; LIGHTING_PASSES],
    cpu_update_ns: Option<Percentiles>,
    cpu_scene_prepare_ns: Option<Percentiles>,
    cpu_renderer_prepare_ns: Option<Percentiles>,
    gpu_visibility_compute_ns: Option<Percentiles>,
    gpu_visibility_draw_ns: Option<Percentiles>,
    cpu_visibility_upload_ns: Option<Percentiles>,
    cpu_surface_acquire_ns: Option<Percentiles>,
    cpu_surface_encode_ns: Option<Percentiles>,
    cpu_surface_submit_ns: Option<Percentiles>,
    cpu_surface_present_ns: Option<Percentiles>,
    cpu_encode_submit_ns: Option<Percentiles>,
    cpu_timestamp_completion_ns: Option<Percentiles>,
    present_complete_interval_ns: Option<Percentiles>,
}

impl Summary {
    fn new(samples: &[Sample]) -> Self {
        let durations = |read: fn(&Sample) -> Option<u64>| {
            Percentiles::new(samples.iter().filter_map(read).map(|ns| ns as f64))
        };
        Self {
            cpu_ns: durations(|s| Some(s.cpu_ns)),
            gpu_ns: Percentiles::new(samples.iter().map(|s| s.gpu_ns)),
            gpu_viewport_ns: Percentiles::new(
                samples.iter().filter_map(|s| s.scopes.gpu_viewport_ns),
            ),
            gpu_lighting_pass_ns: std::array::from_fn(|index| {
                Percentiles::new(samples.iter().filter_map(|s| {
                    let value = s.scopes.gpu_lighting_pass_ns?[index];
                    let active = s
                        .scopes
                        .gpu_lighting_pass_active
                        .map_or(value > 0.0, |passes| passes[index]);
                    active.then_some(value)
                }))
            }),
            cpu_update_ns: durations(|s| s.scopes.cpu_update_ns),
            cpu_scene_prepare_ns: durations(|s| s.scopes.cpu_scene_prepare_ns),
            cpu_renderer_prepare_ns: durations(|s| s.scopes.cpu_renderer_prepare_ns),
            cpu_visibility_upload_ns: durations(|s| s.scopes.cpu_visibility_upload_ns),
            cpu_surface_acquire_ns: durations(|s| s.scopes.cpu_surface_acquire_ns),
            cpu_surface_encode_ns: durations(|s| s.scopes.cpu_surface_encode_ns),
            cpu_surface_submit_ns: durations(|s| s.scopes.cpu_surface_submit_ns),
            cpu_surface_present_ns: durations(|s| s.scopes.cpu_surface_present_ns),
            cpu_encode_submit_ns: durations(|s| s.scopes.cpu_encode_submit_ns),
            cpu_timestamp_completion_ns: durations(|s| s.scopes.cpu_timestamp_completion_ns),
            gpu_visibility_compute_ns: Percentiles::new(
                samples
                    .iter()
                    .filter_map(|s| s.scopes.gpu_visibility_compute_ns),
            ),
            gpu_visibility_draw_ns: Percentiles::new(
                samples
                    .iter()
                    .filter_map(|s| s.scopes.gpu_visibility_draw_ns),
            ),
            present_complete_interval_ns: durations(|s| s.present_complete_interval_ns),
        }
    }
}

#[derive(Serialize)]
struct Percentiles {
    count: usize,
    p50: f64,
    p95: f64,
    p99: f64,
}

impl Percentiles {
    fn new(values: impl Iterator<Item = f64>) -> Option<Self> {
        let mut values: Vec<_> = values.collect();
        let count = values.len();
        if count == 0 {
            return None;
        }
        values.sort_unstable_by(f64::total_cmp);
        let rank = |percent: usize| values[(count * percent).div_ceil(100) - 1];
        Some(Self {
            count,
            p50: rank(50),
            p95: rank(95),
            p99: rank(99),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use serde_json::Value;

    use super::*;

    #[test]
    fn nearest_rank_uses_observed_values_and_preserves_empty_series() {
        let data = Percentiles::new((1..=100).rev().map(f64::from)).unwrap();
        assert_eq!(
            (data.count, data.p50, data.p95, data.p99),
            (100, 50.0, 95.0, 99.0)
        );
        let data = Percentiles::new([2.0, 1.0].into_iter()).unwrap();
        assert_eq!((data.p50, data.p95, data.p99), (1.0, 2.0, 2.0));
        assert!(Percentiles::new(std::iter::empty()).is_none());
    }

    #[test]
    fn indexed_visibility_reports_cpu_fallback_and_keeps_unknown_counts_absent() {
        let mut scopes = Scopes::default();
        let mut frame = PresentedLightingTimings {
            surface_cpu: Some(zeph_rhi::SurfaceCpuTimings {
                acquire_ns: 2,
                prepare_ns: 3,
                encode_ns: 5,
                submit_ns: 7,
                present_ns: 11,
                timestamp_completion_ns: 13,
            }),
            viewport_ns: None,
            lighting_pass_ns: [0.; LIGHTING_PASSES],
            lighting_pass_active: [false; LIGHTING_PASSES],
            visibility_compute_ns: None,
            indexed_visibility: Some(zeph_rhi::IndexedVisibility {
                candidates: 8,
                geometry_groups: 3,
                draw_ranges: 4,
                index_bits: 32,
                cpu_fallback: Some(zeph_rhi::VisibilityComputeLimit::WideIndices),
                cpu_visible_instances: Some(2),
                mesh_upload_bytes: 0,
                mesh_copy_bytes: 0,
                hdr_camera_shade: Some(zeph_rhi::IndexedShadeSubmission {
                    draw_calls: 2,
                    empty_ranges: 2,
                    submitted_ranges: 2,
                    prepass_draw_calls: 0,
                    pipeline_binds: 1,
                    material_binds: 1,
                }),
            }),
        };
        scopes.record_lighting(frame);
        let sample = serde_json::to_value(&scopes).unwrap();
        assert_eq!(sample["cpu_encode_submit_ns"], 12);
        assert_eq!(sample["cpu_surface_present_ns"], 11);
        assert_eq!(sample["cpu_timestamp_completion_ns"], 13);
        let stats = &sample["indexed_visibility"];
        assert_eq!(stats["cpu_fallback"], "wide_indices");
        assert_eq!(stats["cpu_visible_instances"], 2);
        assert_eq!(stats["candidates"], 8);
        assert_eq!(stats["hdr_camera_shade"]["material_binds"], 1);
        frame.indexed_visibility = None;
        scopes.record_lighting(frame);
        assert!(
            serde_json::to_value(scopes)
                .unwrap()
                .get("indexed_visibility")
                .is_none()
        );
    }

    #[test]
    fn receipt_preserves_warmup_rows_but_excludes_them_from_the_summary() -> Result<()> {
        let args = Args::parse(
            [
                "--backend",
                "wgpu",
                "--frames",
                "3",
                "--gpu-timing",
                "--timings-json",
                "unused.json",
                "--warmup",
                "1",
            ]
            .into_iter()
            .map(OsString::from),
        )?
        .unwrap();
        let project = crate::test_showcase::project()?;
        let scene = project.scene_index(Some("hierarchy"))?;
        let mut timings = Timings::new(&args);
        let start = Instant::now();
        for (elapsed, gpu) in [(1, 2000.0), (12, 4.0), (15, 8.0)] {
            timings.record(
                Extent {
                    width: 1920,
                    height: 1080,
                },
                AntiAliasing::Off,
                Duration::from_nanos(elapsed),
                Some(gpu),
                Scopes {
                    cpu_update_ns: Some(2),
                    gpu_viewport_ns: Some(gpu + 5.0),
                    gpu_lighting_pass_ns: Some([gpu, 0.0, 0.0, 0.0, 0.0, 0.0]),
                    gpu_lighting_pass_active: Some([true, false, true, false, false, false]),
                    ..Scopes::default()
                },
                Some((start + Duration::from_nanos(elapsed), WindowMode::Windowed)),
            )?;
        }
        let changed_mode = timings.record(
            Extent {
                width: 1920,
                height: 1080,
            },
            AntiAliasing::Off,
            Duration::from_nanos(1),
            Some(1.0),
            Scopes::default(),
            Some((start + Duration::from_nanos(16), WindowMode::Borderless)),
        );
        assert!(
            changed_mode
                .unwrap_err()
                .to_string()
                .contains("window mode changed")
        );
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("timing.json");
        timings.write(
            &path,
            Run {
                args: &args,
                project: &project,
                scene,
                adapter: "Test Adapter (dx12)",
                driver: Some("Test Driver"),
                mode: Mode::Presented,
            },
        )?;
        let value: Value = serde_json::from_slice(&std::fs::read(path)?)?;
        assert_eq!(value["version"], 1);
        assert_eq!(value["mode"], "presented");
        assert_eq!(value["window_mode"], "windowed");
        assert_eq!(value["backend"], "wgpu");
        assert_eq!(value["adapter"], "Test Adapter (dx12)");
        assert_eq!(value["graphics_api"], "dx12");
        assert_eq!(value["gpu_driver"], "Test Driver");
        assert_eq!(value["scene"], "hierarchy");
        assert_eq!(value["project_title"], project.title);
        assert_eq!(value["anti_aliasing"], "off");
        assert_eq!(value["width"], 1920);
        assert_eq!(value["height"], 1080);
        assert_eq!(value["warmup_frames"], 1);
        assert_eq!(value["measured_frames"], 2);
        assert_eq!(value["samples"][0]["gpu_ns"], 2000.0);
        assert!(value["samples"][0]["present_complete_interval_ns"].is_null());
        assert_eq!(value["samples"][2]["frame"], 2);
        assert_eq!(value["summary"]["gpu_ns"]["p99"], 8.0);
        assert_eq!(value["samples"][0]["gpu_viewport_ns"], 2005.0);
        assert!(value["gpu_viewport_scope"].is_string());
        assert_eq!(
            value["gpu_lighting_pass_scopes"][4],
            "Geometry and depth for ambient occlusion"
        );
        assert_eq!(value["summary"]["gpu_viewport_ns"]["p50"], 9.0);
        assert_eq!(value["summary"]["gpu_lighting_pass_ns"][0]["p99"], 8.0);
        assert!(value["summary"]["gpu_lighting_pass_ns"][1].is_null());
        assert_eq!(value["summary"]["gpu_lighting_pass_ns"][2]["count"], 2);
        assert_eq!(value["summary"]["gpu_lighting_pass_ns"][2]["p50"], 0.0);
        assert_eq!(value["summary"]["present_complete_interval_ns"]["p50"], 3.0);
        assert_eq!(
            value["summary"]["present_complete_interval_ns"]["p95"],
            11.0
        );
        assert_eq!(value["summary"]["cpu_update_ns"]["count"], 2);
        assert!(value["summary"]["cpu_renderer_prepare_ns"].is_null());
        Ok(())
    }
}
