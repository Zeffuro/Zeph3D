use std::{
    f32::consts::TAU,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use eframe::{egui_wgpu, wgpu};
use serde::Serialize;
use serde_json::{Value, json};
use zeph_asset::AssetId;
use zeph_render::{
    EditorCamera, MotionHistory, PreparedTexture, Project, SceneRenderer, SceneTextureCache,
    TextureSource,
};
use zeph_rhi::{
    Frame, HDR_TEMPORAL_RESOLVE_PASS, ResidentVisibilityInstances, TEMPORAL_PASSES, VisibilityFrame,
};
use zeph_rhi_wgpu::WgpuViewport;
use zeph_schedule::FIXED_HZ;

use crate::{
    preview::{SIZE, tick_time},
    viewport_test::benchmark_render_state,
};

#[cfg(feature = "profile-spans")]
mod shadow_profile;

const SCENE: &str = "moving-indexed-hdr";
const PERIOD: u32 = 144;
const WARMUP: u32 = PERIOD / 2;
const SAMPLES: u32 = PERIOD * 2;
const REPEATS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Showcase,
    Dense,
    Redistributed,
}

impl Layout {
    fn label(self) -> &'static str {
        match self {
            Self::Showcase => "showcase",
            Self::Dense => "dense",
            Self::Redistributed => "redistributed",
        }
    }

    fn camera(self, mut camera: EditorCamera, angle: f32) -> Result<EditorCamera> {
        if self == Self::Showcase {
            camera.orbit(0.06 * angle.sin(), 0.035 * angle.cos())?;
        } else {
            let (sin, cos) = angle.sin_cos();
            camera.orbit(0.12 * sin, -0.71 + 0.04 * cos)?;
            camera.dolly(-9.0)?;
            camera.pan([220.0 * sin, 135.0 * cos], SIZE)?;
        }
        Ok(camera)
    }
}

fn redistribute(batch: VisibilityFrame<'_>, angle: f32) -> Result<ResidentVisibilityInstances> {
    let resident = batch
        .resident_instances()
        .context("missing moving residency")?;
    let (sin, cos) = (angle.sin() * 0.9).sin_cos();
    // Opposite rotations interleave distant slots. Keep both groups inside the caster envelope.
    let scale = (sin.abs() + cos.abs()).recip();
    let mut instances = resident.as_slice().to_vec();
    for (slot, instance) in instances.iter_mut().enumerate() {
        let [x, _, z, _] = instance.center_half_size;
        let sin = if slot.is_multiple_of(2) { sin } else { -sin };
        instance.center_half_size[0] = (cos * x - sin * z) * scale;
        instance.center_half_size[2] = (sin * x + cos * z) * scale;
    }
    resident.with_moved_instances(instances)
}

struct Fixture {
    directory: tempfile::TempDir,
    scene: Value,
}

impl Fixture {
    fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let showcase = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let manifest: Value = serde_json::from_slice(&fs::read(showcase.join("project.json"))?)?;
        let scene = manifest["scenes"]
            .as_array()
            .and_then(|scenes| scenes.iter().find(|scene| scene["id"] == SCENE))
            .context("moving indexed Showcase scene is missing")?
            .clone();
        let geometry = &scene["geometry"];
        assert_eq!(geometry["cooked_materials"], true);
        assert_eq!(
            geometry["translation_animation"]["period_ms"]
                .as_u64()
                .context("missing indexed motion period")?
                * u64::from(FIXED_HZ),
            u64::from(PERIOD) * 1000
        );
        let assets = directory.path().join("assets");
        let mesh = AssetId::parse(geometry["mesh"].as_str().context("missing mesh ID")?)?;
        let mesh = mesh.relative_path();
        fs::create_dir_all(assets.join(mesh.parent().context("missing mesh directory")?))?;
        fs::copy(showcase.join("assets").join(&mesh), assets.join(&mesh))?;
        let textures = PathBuf::from("texture");
        fs::create_dir(assets.join(&textures))?;
        for entry in fs::read_dir(showcase.join("assets").join(&textures))? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                fs::copy(entry.path(), assets.join(&textures).join(entry.file_name()))?;
            }
        }
        Ok(Self { directory, scene })
    }

    fn project(&self, side: usize, hdr: bool, layout: Layout) -> Result<Project> {
        let mut scene = self.scene.clone();
        scene["geometry"]["side"] = json!(side);
        if !hdr {
            scene["hdr"] = Value::Null;
        } else if layout != Layout::Showcase {
            scene["hdr"]["shadow_cascades"] =
                json!({ "split_depth": 60.0, "blend_width": 12.0, "far_depth": 100.0 });
        }
        let manifest = json!({
            "version": 1,
            "title": "Sustained moving indexed Showcase",
            "default_scene": SCENE,
            "scenes": [scene],
        });
        fs::write(
            self.directory.path().join("project.json"),
            serde_json::to_vec(&manifest)?,
        )?;
        Project::load(self.directory.path())
    }
}

#[derive(Debug, PartialEq, Serialize)]
struct Probe {
    tick: u32,
    first_slot: [f32; 4],
    camera_eye: [f32; 3],
    camera_visible_cpu: usize,
    shadow_instances: Option<usize>,
}

#[derive(Default)]
struct Timings {
    extraction: Vec<f64>,
    bind_and_submit: Vec<f64>,
    cpu_to_submit: Vec<f64>,
    gpu_viewport: Vec<f64>,
    serialized_wall: Vec<f64>,
    fixture: Vec<f64>,
}

impl Timings {
    fn summary(mut self) -> Value {
        json!({
            "extraction_ns": percentiles(&mut self.extraction),
            "bind_and_submit_ns": percentiles(&mut self.bind_and_submit),
            "cpu_to_submit_ns": percentiles(&mut self.cpu_to_submit),
            "gpu_viewport_ns": percentiles(&mut self.gpu_viewport),
            "serialized_wall_ns": percentiles(&mut self.serialized_wall),
            "fixture_ns": percentiles(&mut self.fixture),
        })
    }
}

fn percentiles(values: &mut [f64]) -> Value {
    assert_eq!(values.len(), SAMPLES as usize);
    values.sort_unstable_by(f64::total_cmp);
    let rank = |percent: usize| values[(values.len() * percent).div_ceil(100) - 1];
    json!({ "p50": rank(50), "p95": rank(95), "p99": rank(99), "max": rank(100) })
}

fn trace(
    state: &egui_wgpu::RenderState,
    project: &Project,
    side: usize,
    hdr: bool,
    taa: bool,
    repeat: usize,
    layout: Layout,
) -> Result<Vec<Probe>> {
    let index = project.scene_index(Some(SCENE))?;
    let scene = &project.scenes[index];
    let base_camera = EditorCamera::for_scene(scene);
    let mut renderer = SceneRenderer::authored(project, index)?;
    let mut viewport = WgpuViewport::new(&state.adapter, &state.device, &state.queue, SIZE)?;
    ensure!(
        viewport.gpu_diagnostics_supported(),
        "GPU timestamps are required"
    );
    let mut textures = SceneTextureCache::default();
    let mut motion = MotionHistory::default();
    let mut timings = Timings::default();
    #[cfg(feature = "profile-spans")]
    let (_profile_guard, mut profile) =
        (shadow_profile::start(), shadow_profile::Profile::default());
    let mut probes = Vec::new();
    let mut passes = &[][..];
    for tick in 0..WARMUP + SAMPLES {
        let angle = TAU * (tick % PERIOD) as f32 / PERIOD as f32;
        let camera = layout.camera(base_camera, angle)?;
        let time = tick_time(tick);
        let id = u64::from(tick);
        let start = Instant::now();
        renderer.prepare_textures(project, &mut textures, |source| match source {
            TextureSource::White => viewport.upload_texture(TextureSource::white_upload()),
            TextureSource::Environment(map) => {
                viewport.upload_texture(TextureSource::environment_upload(map))
            }
            TextureSource::Cooked(_, source) => {
                let texture = PreparedTexture::new(source, false, |format| {
                    viewport.supports_texture_format(format)
                })?;
                viewport.upload_texture(texture.upload())
            }
        })?;
        let frame = if taa {
            let (frame, _) = renderer.frame_at_current_pose_with_motion(
                project,
                SIZE,
                time,
                Some(&camera),
                &mut motion,
            )?;
            frame
        } else {
            renderer.frame_at_current_pose_with_camera(project, SIZE, time, &camera)?
        };
        let extracted = start.elapsed();
        frame.with_textures(&textures, scene.texture_id(), |frame| {
            let (snapshot, fixture_time) = if layout == Layout::Redistributed {
                let begin = Instant::now();
                let batch = frame.visibility.context("missing indexed batch")?;
                let snapshot = redistribute(batch, angle)?;
                (Some(snapshot), begin.elapsed())
            } else {
                (None, Duration::ZERO)
            };
            let visibility = match (frame.visibility, &snapshot) {
                (Some(batch), Some(snapshot)) => Some(
                    VisibilityFrame::with_mesh(
                        batch.view,
                        batch.mesh().context("missing indexed mesh")?,
                        snapshot,
                    )
                    .with_transparency(batch.transparency()),
                ),
                (batch, _) => batch,
            };
            let frame = Frame {
                visibility,
                ..frame
            };
            let (submission, history_samples) = if taa {
                let temporal = viewport
                    .draw_temporal(frame, &[], tick > 0, Some(id))?
                    .context("indexed temporal path rejected the Showcase frame")?;
                (
                    temporal.diagnostics.context("missing TAA diagnostics")?,
                    Some(temporal.samples),
                )
            } else {
                (viewport.draw_with_diagnostics(frame, id)?, None)
            };
            let submitted = start.elapsed() - fixture_time;
            #[cfg(feature = "profile-spans")]
            profile.finish_frame(hdr, tick >= WARMUP);
            state.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_secs(10)),
            })?;
            let complete = start.elapsed() - fixture_time;
            let (sample_id, gpu_ns) = viewport
                .poll_diagnostics()?
                .context("missing GPU timestamp")?;
            assert_eq!(sample_id, id);
            assert!(gpu_ns.is_finite() && gpu_ns > 0.0);
            assert_eq!(submission.visibility_candidates, Some(side * side));
            assert!(submission.gpu_sampled && submission.gpu_visibility);
            assert!(submission.textured_draw_calls > 0 && submission.masked_draw_calls > 0);
            assert_eq!(frame.lighting.is_some(), hdr);
            assert_eq!(submission.indexed_shadow_instances.is_some(), hdr);
            if layout != Layout::Showcase
                && let Some(lighting) = &frame.lighting
            {
                assert!(lighting.uses_cascaded_shadows());
            }
            if let Some(samples) = history_samples {
                assert_eq!(samples, (tick + 1).min(8) as u8);
                let (velocity, resolve) = if hdr {
                    ("HDR shade and indexed velocity", HDR_TEMPORAL_RESOLVE_PASS)
                } else {
                    ("Temporal raster and indexed velocity", TEMPORAL_PASSES[1])
                };
                assert!(submission.passes.contains(&velocity));
                assert!(submission.passes.contains(&resolve));
            }
            passes = submission.passes;
            if tick >= WARMUP {
                timings.extraction.push(extracted.as_nanos() as f64);
                timings
                    .bind_and_submit
                    .push((submitted - extracted).as_nanos() as f64);
                timings.cpu_to_submit.push(submitted.as_nanos() as f64);
                timings.gpu_viewport.push(gpu_ns);
                timings.serialized_wall.push(complete.as_nanos() as f64);
                timings.fixture.push(fixture_time.as_nanos() as f64);
            }
            let probe_count = if layout == Layout::Showcase { 2 } else { 4 };
            if tick >= WARMUP
                && tick < WARMUP + probe_count * PERIOD / 4
                && (tick - WARMUP).is_multiple_of(PERIOD / 4)
            {
                let batch = frame.visibility.context("missing indexed batch")?;
                let instances = batch.instances();
                let mut visible = Vec::new();
                batch.view.select(instances, &mut visible);
                assert!(!visible.is_empty() && visible.len() < side * side);
                if layout != Layout::Showcase {
                    assert!(
                        visible.len() >= 2_000,
                        "only {} visible panels",
                        visible.len()
                    );
                }
                probes.push(Probe {
                    tick,
                    first_slot: instances[0].center_half_size,
                    camera_eye: camera.eye(),
                    camera_visible_cpu: visible.len(),
                    shadow_instances: submission.indexed_shadow_instances,
                });
            }
            Ok(())
        })?;
    }
    assert_ne!(probes[0].first_slot, probes[1].first_slot);
    assert_ne!(probes[0].camera_eye, probes[1].camera_eye);
    if layout == Layout::Redistributed {
        let [x0, _, z0, _] = probes[0].first_slot;
        let [x1, _, z1, _] = probes[1].first_slot;
        assert!((x1 - x0).hypot(z1 - z0) >= 20.0);
    }
    let timing = timings.summary();
    #[cfg(feature = "profile-spans")]
    let timing = {
        let mut timing = timing;
        timing["cpu_scopes"] = profile.summary();
        timing
    };
    println!(
        "EDITOR_INDEXED_MOTION_V1 {}",
        json!({
            "scene": SCENE,
            "side": side,
            "candidates": side * side,
            "layout": layout.label(),
            "hdr": hdr,
            "taa": taa,
            "repeat": repeat + 1,
            "warmup": WARMUP,
            "samples": SAMPLES,
            "animation_period_ticks": PERIOD,
            "width": SIZE.width,
            "height": SIZE.height,
            "passes": passes,
            "probes": probes,
            "timings": timing,
        })
    );
    Ok(probes)
}

#[test]
#[ignore = "sustained native indexed motion and GPU timestamp measurement"]
fn sustained_indexed_motion_trace() -> Result<()> {
    let fixture = Fixture::new()?;
    let state = benchmark_render_state()?;
    for side in [64, 256] {
        for hdr in [false, true] {
            trace_pairs(&fixture, &state, side, hdr, Layout::Showcase)?;
        }
    }
    Ok(())
}

fn trace_pairs(
    fixture: &Fixture,
    state: &egui_wgpu::RenderState,
    side: usize,
    hdr: bool,
    layout: Layout,
) -> Result<()> {
    let project = fixture.project(side, hdr, layout)?;
    for repeat in 0..REPEATS {
        let taa_first = repeat % 2 == 1;
        let first = trace(state, &project, side, hdr, taa_first, repeat, layout)?;
        let second = trace(state, &project, side, hdr, !taa_first, repeat, layout)?;
        assert_eq!(first, second);
    }
    Ok(())
}

#[test]
#[ignore = "sustained dense native rendering and shadow culling measurement"]
fn sustained_dense_indexed_motion_trace() -> Result<()> {
    let fixture = Fixture::new()?;
    let state = benchmark_render_state()?;
    for layout in [Layout::Dense, Layout::Redistributed] {
        for hdr in [false, true] {
            trace_pairs(&fixture, &state, 256, hdr, layout)?;
        }
    }
    Ok(())
}
