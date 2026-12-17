use std::{
    borrow::Cow,
    cell::OnceCell,
    collections::{VecDeque, hash_map::RandomState},
    hash::BuildHasher,
    time::{Duration, Instant},
};

use serde::Serialize;
use zeph_rhi::graph::CompiledGraph;

mod console;
mod destinations;
mod memory;
mod overview;
mod render_graph;
mod selection;
mod view;

use destinations::LogLink;
pub(super) use destinations::{LogLocation, LogTarget};
pub(super) use memory::GpuMemorySample;

#[cfg(test)]
pub(super) use console::link_rect;

#[cfg(test)]
mod tests;

const SAMPLE_CAPACITY: usize = 240;
const FPS_WINDOW: Duration = Duration::from_secs(1);
const LOG_CAPACITY: usize = 128;
const LOG_MESSAGE_BYTES: usize = 2_048;
const CPU_SCOPE: &str = "CPU viewport update";
const GPU_SCOPE: &str = "GPU viewport commands";

#[derive(Clone, Copy, Default, Serialize)]
pub(super) struct Availability {
    pub gpu_timestamps: bool,
    pub collider_overlay: bool,
}

#[derive(Serialize)]
pub(super) struct Resources {
    pub adapter: String,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub anti_aliasing: &'static str,
    pub cached_viewport_textures: usize,
    pub scene_assets: Option<Vec<String>>,
}

#[derive(Clone, Default, Serialize)]
pub(super) struct Submission {
    pub draw_calls: usize,
    pub vertices: Option<usize>,
    pub visibility_candidates: Option<usize>,
    pub indexed_visibility: Option<zeph_rhi_wgpu::IndexedVisibility>,
    pub authored_batching: Option<zeph_render::AuthoredBatching>,
    pub gpu_visibility: bool,
    pub gpu_visibility_sampled: bool,
    pub gpu_visible_instances: Option<u32>,
    pub textured_draw_calls: usize,
    pub masked_draw_calls: usize,
    pub alpha_coverage_draw_calls: usize,
    pub blended_draw_calls: usize,
    pub local_lights: Option<u32>,
    pub shadow_cascades: u32,
    pub local_shadow_faces: u32,
    pub indexed_shadow_instances: Option<usize>,
    pub indexed_blend_instances: Option<usize>,
    pub indexed_transparency: Option<zeph_render::VisibilityTransparency>,
    pub weighted_attachment_bytes: u64,
    pub fog_active: bool,
    pub height_fog_active: bool,
    pub bloom_active: bool,
    pub grade_active: bool,
    pub ao_active: bool,
    pub passes: Cow<'static, [&'static str]>,
    pub gpu_sampled: bool,
}

#[derive(Clone, Serialize)]
pub(super) struct Sample {
    pub id: u64,
    pub viewport_cpu_ns: u64,
    pub gpu_viewport_ns: Option<f64>,
    pub tick: u32,
    pub scene: String,
    pub submission: Submission,
    #[serde(skip)]
    pub graph: Option<&'static CompiledGraph>,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LogLevel {
    Status,
    Error,
}

#[derive(Serialize)]
struct Log {
    level: LogLevel,
    message: String,
    truncated: bool,
    occurrences: u64,
    #[serde(skip)]
    scene: Option<String>,
    #[serde(skip)]
    overflow_hash: Option<u64>,
    #[serde(skip)]
    recorded: Instant,
    #[serde(skip)]
    wall_time: String,
    #[serde(skip)]
    links: Vec<LogLink>,
}

#[derive(Serialize)]
struct TimingSummary {
    viewport_cpu_ns: Option<Percentiles>,
    gpu_viewport_ns: Option<Percentiles>,
}

#[derive(Serialize)]
struct Percentiles {
    count: usize,
    p50: f64,
    p95: f64,
    p99: f64,
}

impl Percentiles {
    fn from_samples(mut samples: Vec<f64>) -> Option<Self> {
        let count = samples.len();
        if count == 0 {
            return None;
        }
        samples.sort_unstable_by(f64::total_cmp);
        let rank = |percent: usize| samples[(count * percent).div_ceil(100) - 1];
        Some(Self {
            count,
            p50: rank(50),
            p95: rank(95),
            p99: rank(99),
        })
    }
}

#[derive(Serialize)]
struct Snapshot<'a> {
    requested: bool,
    active: bool,
    availability: Availability,
    collider_overlay: bool,
    cpu_scope: &'static str,
    gpu_scope: &'static str,
    sample_count: usize,
    pinned_sample: Option<&'a Sample>,
    viewport_fps: Option<f64>,
    log_count: usize,
    summary: &'a TimingSummary,
    samples: Vec<&'a Sample>,
    logs: Vec<&'a Log>,
    resources: Option<Resources>,
    gpu_memory: Option<&'a GpuMemorySample>,
}

struct PreviousMessage {
    prefix: String,
    overflow_hash: Option<u64>,
    location: Option<LogLocation>,
}

pub(super) struct Profiler {
    enabled: bool,
    active: bool,
    page: view::Page,
    next_id: u64,
    samples: VecDeque<Sample>,
    pinned: Option<Box<Sample>>,
    frame_times: VecDeque<Instant>,
    summary: OnceCell<TimingSummary>,
    logs: VecDeque<Log>,
    console: console::Console,
    previous_status: Option<PreviousMessage>,
    previous_error: Option<PreviousMessage>,
    log_hasher: RandomState,
    pub(super) gpu_memory: Option<GpuMemorySample>,
}

impl Default for Profiler {
    fn default() -> Self {
        Self {
            enabled: true,
            active: false,
            page: view::Page::Overview,
            next_id: 0,
            samples: VecDeque::new(),
            pinned: None,
            frame_times: VecDeque::new(),
            summary: OnceCell::new(),
            logs: VecDeque::new(),
            console: console::Console::default(),
            previous_status: None,
            previous_error: None,
            log_hasher: RandomState::new(),
            gpu_memory: None,
        }
    }
}

impl Profiler {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.set_active(false);
        }
    }

    pub fn set_active(&mut self, visible: bool) {
        self.active = self.enabled && visible;
        if !self.active {
            self.frame_times.clear();
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }

    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn clear_samples(&mut self) {
        self.samples.clear();
        self.pinned = None;
        self.frame_times.clear();
        self.summary.take();
        self.gpu_memory = None;
    }

    pub fn record(&mut self, sample: Sample) {
        if self.active {
            push_bounded(&mut self.samples, SAMPLE_CAPACITY, sample);
            self.summary.take();
        }
    }

    pub fn record_viewport_frame(&mut self, time: Instant) {
        while self
            .frame_times
            .front()
            .is_some_and(|first| time.duration_since(*first) >= FPS_WINDOW)
        {
            self.frame_times.pop_front();
        }
        push_bounded(&mut self.frame_times, SAMPLE_CAPACITY, time);
    }

    fn viewport_fps(&self, now: Instant) -> Option<(f64, Duration)> {
        let last = *self.frame_times.back()?;
        let expires = FPS_WINDOW.checked_sub(now.duration_since(last))?;
        let elapsed = last.duration_since(*self.frame_times.front()?);
        if elapsed.is_zero() || expires.is_zero() {
            return None;
        }
        Some((
            (self.frame_times.len() - 1) as f64 / elapsed.as_secs_f64(),
            expires,
        ))
    }

    pub fn apply_gpu(&mut self, id: u64, ns: f64) {
        if !ns.is_finite() || ns < 0.0 {
            return;
        }
        let current = self.samples.iter_mut().rev().find(|sample| sample.id == id);
        let pinned = self.pinned.as_deref_mut().filter(|sample| sample.id == id);
        for sample in current.into_iter().chain(pinned) {
            if sample.submission.gpu_sampled && sample.gpu_viewport_ns.is_none() {
                sample.gpu_viewport_ns = Some(ns);
                self.summary.take();
            }
        }
    }

    pub fn apply_gpu_visibility(&mut self, id: u64, count: u32) {
        let current = self.samples.iter_mut().rev().find(|sample| sample.id == id);
        let pinned = self.pinned.as_deref_mut().filter(|sample| sample.id == id);
        for sample in current.into_iter().chain(pinned) {
            let submission = &mut sample.submission;
            if submission.gpu_visibility_sampled
                && submission.gpu_visible_instances.is_none()
                && submission
                    .visibility_candidates
                    .is_some_and(|candidates| count as usize <= candidates)
            {
                submission.gpu_visible_instances = Some(count);
            }
        }
    }

    #[cfg(test)]
    pub fn note_status(&mut self, status: &str, error: Option<&str>) {
        self.note_scene_status(status, error, None);
    }

    pub fn note_scene_status(&mut self, status: &str, error: Option<&str>, scene: Option<&str>) {
        note_message(
            &mut self.logs,
            &mut self.previous_status,
            &self.log_hasher,
            status,
            LogLevel::Status,
            scene,
        );
        if let Some(error) = error {
            note_message(
                &mut self.logs,
                &mut self.previous_error,
                &self.log_hasher,
                error,
                LogLevel::Error,
                scene,
            );
        } else {
            self.previous_error = None;
        }
    }

    pub fn note_command_error(&mut self, message: &str, scene: Option<&str>) {
        let (prefix, overflow_hash) = bound_message(message, &self.log_hasher);
        push_log(
            &mut self.logs,
            LogLevel::Error,
            prefix,
            overflow_hash,
            scene,
            Vec::new(),
        );
    }

    pub fn note_linked_error(
        &mut self,
        message: &str,
        targets: impl IntoIterator<Item = LogTarget>,
    ) {
        let (prefix, overflow_hash) = bound_message(message, &self.log_hasher);
        let links = LogLink::for_message(prefix, targets);
        push_log(
            &mut self.logs,
            LogLevel::Error,
            prefix,
            overflow_hash,
            None,
            links,
        );
    }

    pub fn inspect(
        &self,
        limit: usize,
        availability: Availability,
        resources: Option<Resources>,
        collider_overlay: bool,
    ) -> impl Serialize + '_ {
        Snapshot {
            requested: self.enabled,
            active: self.active,
            availability,
            collider_overlay,
            cpu_scope: CPU_SCOPE,
            gpu_scope: GPU_SCOPE,
            sample_count: self.samples.len(),
            pinned_sample: self.pinned.as_deref(),
            viewport_fps: self.viewport_fps(Instant::now()).map(|(fps, _)| fps),
            log_count: self.logs.len(),
            summary: self.summary(),
            samples: self
                .samples
                .iter()
                .skip(self.samples.len().saturating_sub(limit))
                .collect(),
            logs: self
                .logs
                .iter()
                .skip(self.logs.len().saturating_sub(limit))
                .collect(),
            resources,
            gpu_memory: self.gpu_memory.as_ref(),
        }
    }

    fn summary(&self) -> &TimingSummary {
        self.summary.get_or_init(|| TimingSummary {
            viewport_cpu_ns: Percentiles::from_samples(
                self.samples
                    .iter()
                    .map(|sample| sample.viewport_cpu_ns as f64)
                    .collect(),
            ),
            gpu_viewport_ns: Percentiles::from_samples(
                self.samples
                    .iter()
                    .filter_map(|sample| sample.gpu_viewport_ns)
                    .collect(),
            ),
        })
    }
}

impl super::Editor {
    pub(super) fn report_action_error(&mut self, error: String) {
        self.error = Some(error);
        self.profiler.previous_error = None;
        self.note_console_status();
    }
}

fn note_message(
    logs: &mut VecDeque<Log>,
    previous: &mut Option<PreviousMessage>,
    hasher: &RandomState,
    message: &str,
    level: LogLevel,
    scene: Option<&str>,
) {
    let (prefix, overflow_hash) = bound_message(message, hasher);
    let target = scene.zip(LogLocation::message_references(prefix));
    if previous.as_ref().is_some_and(|previous| {
        previous.prefix == prefix
            && previous.overflow_hash == overflow_hash
            && previous
                .location
                .as_ref()
                .map(|location| location.scene.as_str())
                == target.map(|(scene, _)| scene)
    }) {
        return;
    }
    let location = target.map(|(scene, (entity, _))| LogLocation {
        scene: scene.to_owned(),
        entity: entity.to_owned(),
    });
    *previous = Some(PreviousMessage {
        prefix: prefix.to_owned(),
        overflow_hash,
        location: location.clone(),
    });
    let source = target
        .and_then(|(_, (_, script))| script)
        .and_then(|id| zeph_asset::AssetId::parse(id).ok());
    let links = LogLink::for_message(
        prefix,
        location
            .map(LogTarget::Entity)
            .into_iter()
            .chain(source.map(LogTarget::Script)),
    );
    push_log(logs, level, prefix, overflow_hash, scene, links);
}

fn bound_message<'a>(message: &'a str, hasher: &RandomState) -> (&'a str, Option<u64>) {
    let prefix = &message[..message.floor_char_boundary(LOG_MESSAGE_BYTES)];
    let hash = (prefix.len() < message.len()).then(|| hasher.hash_one(message));
    (prefix, hash)
}

fn push_log(
    logs: &mut VecDeque<Log>,
    level: LogLevel,
    prefix: &str,
    overflow_hash: Option<u64>,
    scene: Option<&str>,
    links: Vec<LogLink>,
) {
    if level == LogLevel::Error
        && let Some(log) = logs.back_mut()
        && log.level == level
        && log.message == prefix
        && log.overflow_hash == overflow_hash
        && log.scene.as_deref() == scene
        && log.links == links
    {
        log.occurrences = log.occurrences.saturating_add(1);
        return;
    }
    push_bounded(
        logs,
        LOG_CAPACITY,
        Log {
            level,
            message: prefix.to_owned(),
            truncated: overflow_hash.is_some(),
            occurrences: 1,
            scene: scene.map(str::to_owned),
            overflow_hash,
            recorded: Instant::now(),
            wall_time: console::wall_time(),
            links,
        },
    );
}

fn push_bounded<T>(ring: &mut VecDeque<T>, capacity: usize, item: T) {
    if ring.len() == capacity {
        ring.pop_front();
    }
    ring.push_back(item);
}
