use std::{
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::mpsc::{self, Receiver, TryRecvError},
};

use anyhow::{Context, Result, anyhow, ensure};
use zeph_rhi::{
    AlphaMode, AntiAliasing, Frame, HDR_TEMPORAL_DEPTH_COPY_PASS, HDR_TEMPORAL_LAYERS_PASS,
    IndexedTransparency, graph::CompiledGraph,
};

use super::temporal::HdrReprojection;

use crate::{
    IndexedVisibility, gpu_errors,
    visibility::{IndexedBlendWork, IndexedShadowWork},
};

pub(super) const FEATURES: wgpu::Features =
    wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
const QUERY_BYTES: u64 = 2 * wgpu::QUERY_SIZE as u64;
const COUNT_BYTES: u64 = size_of::<u32>() as u64;
const READBACK_BYTES: u64 = QUERY_BYTES + COUNT_BYTES;

pub(super) fn temporal_indexed_motion_passes(
    blend: Option<IndexedTransparency>,
    cull: bool,
) -> &'static [&'static str] {
    static PASSES: [std::sync::OnceLock<Box<[&str]>>; 6] =
        [const { std::sync::OnceLock::new() }; 6];
    let mode = match blend {
        None => 0,
        Some(IndexedTransparency::Sorted) => 1,
        Some(IndexedTransparency::Weighted) => 2,
    };
    PASSES[2 * mode + usize::from(cull)].get_or_init(|| {
        let mut passes = zeph_rhi::temporal_passes(blend, cull).to_vec();
        passes[usize::from(cull)] = "Temporal raster and indexed velocity";
        passes.into_boxed_slice()
    })
}

pub(super) fn temporal_hdr_passes(
    frame: Frame<'_>,
    gpu_visibility: bool,
    reprojection: HdrReprojection,
    graph: Option<&CompiledGraph>,
) -> &'static [&'static str] {
    const WEIGHTED: [&str; 2] = [
        "weighted transparency accumulation",
        "weighted transparency resolve",
    ];
    static PASSES: [std::sync::OnceLock<Box<[&str]>>; 256] =
        [const { std::sync::OnceLock::new() }; 256];
    let lighting = frame.lighting.unwrap();
    let local = lighting.uses_local_shadows();
    let ao = lighting.uses_ao();
    let bloom = lighting.uses_bloom();
    let has_pass =
        |name| graph.is_some_and(|graph| graph.passes().iter().any(|pass| pass.name() == name));
    let depth_copy = has_pass(HDR_TEMPORAL_DEPTH_COPY_PASS);
    let layers = has_pass(HDR_TEMPORAL_LAYERS_PASS);
    let weighted = has_pass(WEIGHTED[0]);
    let composition = usize::from(layers) + usize::from(depth_copy) + 3 * usize::from(weighted);
    let slot = 64 * composition
        + 16 * reprojection as usize
        + 8 * usize::from(gpu_visibility)
        + 4 * usize::from(local)
        + 2 * usize::from(ao)
        + usize::from(bloom);
    PASSES[slot].get_or_init(|| {
        let mut passes = Vec::new();
        if gpu_visibility {
            passes.push("Frustum cull");
        }
        passes.push("Directional shadow");
        if local {
            passes.push("Local shadow");
        }
        if ao {
            passes.push("AO geometry");
        }
        passes.push(match reprojection {
            HdrReprojection::Indexed => "HDR shade and indexed velocity",
            HdrReprojection::Mixed => "HDR shade and mixed velocity",
            _ => "HDR shade",
        });
        if depth_copy {
            passes.push(HDR_TEMPORAL_DEPTH_COPY_PASS);
        }
        match reprojection {
            HdrReprojection::Camera => passes.push("HDR temporal reprojection"),
            HdrReprojection::Stream => passes.push("HDR temporal velocity"),
            HdrReprojection::Indexed | HdrReprojection::Mixed => {}
        }
        passes.extend([
            zeph_rhi::HDR_TEMPORAL_RESOLVE_PASS,
            zeph_rhi::HDR_TEMPORAL_COMPOSE_PASS,
        ]);
        if layers {
            passes.push(HDR_TEMPORAL_LAYERS_PASS);
        }
        if weighted {
            passes.extend(WEIGHTED);
        }
        if bloom {
            passes.push("HDR bloom");
        }
        passes.push("HDR resolve");
        passes.into_boxed_slice()
    })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ViewportSubmission {
    pub passes: &'static [&'static str],
    pub graph: Option<&'static zeph_rhi::graph::CompiledGraph>,
    pub draw_calls: usize,
    /// Direct draw vertex references across all passes. Indirect instance counts stay on the GPU.
    pub vertices: Option<usize>,
    pub textured_draw_calls: usize,
    pub masked_draw_calls: usize,
    /// Camera draw calls using four-sample alpha coverage, included in masked_draw_calls.
    pub alpha_coverage_draw_calls: usize,
    pub blended_draw_calls: usize,
    pub local_lights: Option<u32>,
    pub shadow_cascades: u32,
    pub local_shadow_faces: u32,
    pub fog_active: bool,
    pub height_fog_active: bool,
    pub bloom_active: bool,
    pub grade_active: bool,
    pub ao_active: bool,
    pub visibility_candidates: Option<usize>,
    pub indexed_visibility: Option<IndexedVisibility>,
    /// Submitted caster instances summed across the indexed shadow tiles.
    pub indexed_shadow_instances: Option<usize>,
    /// Submitted instances summed across the indexed blend runs.
    pub indexed_blend_instances: Option<usize>,
    /// Effective mode for a frame with indexed Blend ranges.
    pub indexed_transparency: Option<IndexedTransparency>,
    /// Logical bytes for the active weighted color attachments.
    pub weighted_attachment_bytes: u64,
    pub gpu_visibility: bool,
    pub gpu_sampled: bool,
    pub gpu_visibility_sampled: bool,
    pub ascii_glyphs: bool,
    pub motion_vectors: bool,
}

impl ViewportSubmission {
    pub(super) fn record(
        frame: Frame<'_>,
        visibility_candidates: Option<usize>,
        direct_visibility_indices: Option<usize>,
        indexed_shadow_work: Option<IndexedShadowWork>,
        indexed_blend_work: Option<IndexedBlendWork>,
        anti_aliasing: AntiAliasing,
        (premultiply, gpu_sampled): (bool, bool),
    ) -> Self {
        let gpu_visibility = frame.visibility.is_some() && direct_visibility_indices.is_none();
        let blend_runs = indexed_blend_work.as_ref().map_or(0, |work| work.runs);
        let blend_indices = indexed_blend_work.as_ref().map_or(0, |work| work.indices);
        let indexed_transparency = indexed_blend_work
            .as_ref()
            .and_then(|work| work.transparency);
        let weighted_attachment_bytes = indexed_blend_work
            .as_ref()
            .map_or(0, |work| work.weighted_attachment_bytes);
        let weighted_resolve = usize::from(weighted_attachment_bytes != 0);
        let fxaa = anti_aliasing == AntiAliasing::Fxaa;
        let bloom_active = frame.lighting.is_some_and(|lighting| lighting.uses_bloom());
        let ao_active = frame.lighting.is_some_and(|lighting| lighting.uses_ao());
        let shadow_cascades = frame.lighting.map_or(0, |lighting| {
            1 + u32::from(lighting.uses_cascaded_shadows())
        });
        let local_shadow_faces = frame
            .lighting
            .map_or(0, |lighting| lighting.local_shadow_face_count());
        let indexed_stream = if frame.visibility.is_some()
            && frame
                .lighting
                .is_none_or(|lighting| lighting.shows_overlay())
        {
            frame.stream_draws()
        } else {
            &[]
        };
        let (passes, draw_calls, vertices): (&[_], _, _) = if let Some(lighting) = frame.lighting {
            let passes: &[_] = match (bloom_active, ao_active, local_shadow_faces > 0) {
                (true, true, true) => &[
                    "Frustum cull",
                    "Directional shadow",
                    "Local shadow",
                    "AO geometry",
                    "HDR shade",
                    "HDR bloom",
                    "HDR resolve",
                    "FXAA",
                ],
                (false, true, true) => &[
                    "Frustum cull",
                    "Directional shadow",
                    "Local shadow",
                    "AO geometry",
                    "HDR shade",
                    "HDR resolve",
                    "FXAA",
                ],
                (true, false, true) => &[
                    "Frustum cull",
                    "Directional shadow",
                    "Local shadow",
                    "HDR shade",
                    "HDR bloom",
                    "HDR resolve",
                    "FXAA",
                ],
                (false, false, true) => &[
                    "Frustum cull",
                    "Directional shadow",
                    "Local shadow",
                    "HDR shade",
                    "HDR resolve",
                    "FXAA",
                ],
                (true, true, false) => &[
                    "Frustum cull",
                    "Directional shadow",
                    "AO geometry",
                    "HDR shade",
                    "HDR bloom",
                    "HDR resolve",
                    "FXAA",
                ],
                (false, true, false) => &[
                    "Frustum cull",
                    "Directional shadow",
                    "AO geometry",
                    "HDR shade",
                    "HDR resolve",
                    "FXAA",
                ],
                (true, false, false) => &[
                    "Frustum cull",
                    "Directional shadow",
                    "HDR shade",
                    "HDR bloom",
                    "HDR resolve",
                    "FXAA",
                ],
                (false, false, false) => &[
                    "Frustum cull",
                    "Directional shadow",
                    "HDR shade",
                    "HDR resolve",
                    "FXAA",
                ],
            };
            let solid_passes =
                (shadow_cascades + local_shadow_faces) as usize + usize::from(ao_active);
            let geometry_passes = 1 + solid_passes;
            let fullscreen_passes = 1 + usize::from(bloom_active);
            let solid_draws = frame.draws.iter().filter(|draw| {
                draw.alpha != AlphaMode::Blend && draw.lighting_material_bindings().is_some()
            });
            let (solid_draw_calls, solid_vertices) = solid_draws
                .fold((0, 0), |(calls, vertices), draw| {
                    (calls + 1, vertices + draw.vertex_count as usize)
                });
            let passes = &passes[usize::from(!gpu_visibility)..passes.len() - usize::from(!fxaa)];
            if let Some(shadows) = &indexed_shadow_work {
                let camera_passes = 1 + usize::from(ao_active);
                let shadow_draws = shadows.tiles * solid_draw_calls;
                let camera_draws = usize::from(direct_visibility_indices != Some(0))
                    * camera_passes
                    * solid_draw_calls;
                (
                    passes,
                    fullscreen_passes
                        + shadow_draws
                        + camera_draws
                        + blend_runs
                        + indexed_stream.len(),
                    direct_visibility_indices.map(|indices| {
                        3 * fullscreen_passes
                            + camera_passes * indices
                            + shadows.instances * solid_vertices
                            + blend_indices
                            + if indexed_stream.is_empty() {
                                0
                            } else {
                                frame.vertices.len()
                            }
                    }),
                )
            } else {
                (
                    passes,
                    usize::from(!lighting.vertices.is_empty()) * geometry_passes
                        + fullscreen_passes
                        + frame.draws.len()
                        + solid_passes * solid_draw_calls,
                    Some(
                        geometry_passes * lighting.vertices.len()
                            + 3 * fullscreen_passes
                            + frame.vertices.len()
                            + solid_passes * solid_vertices,
                    ),
                )
            }
        } else {
            let passes: &[_] = match fxaa {
                true => &["Frustum cull", "Draw", "FXAA", "Premultiply alpha"],
                false => &["Frustum cull", "Draw", "Premultiply alpha"],
            };
            let passes =
                &passes[usize::from(!gpu_visibility)..passes.len() - usize::from(!premultiply)];
            let overlay_draws = usize::from(premultiply);
            let indexed_draws = if frame.draws.is_empty() {
                1
            } else {
                frame
                    .draws
                    .iter()
                    .filter(|draw| draw.alpha != AlphaMode::Blend)
                    .count()
            };
            if gpu_visibility {
                (
                    passes,
                    indexed_draws + indexed_stream.len() + overlay_draws + blend_runs,
                    None,
                )
            } else if let Some(indices) = direct_visibility_indices {
                (
                    passes,
                    usize::from(indices > 0) * indexed_draws
                        + indexed_stream.len()
                        + overlay_draws
                        + blend_runs,
                    Some(indices + frame.vertices.len() + 3 * overlay_draws + blend_indices),
                )
            } else {
                (
                    passes,
                    frame.draws.len() + overlay_draws,
                    Some(frame.vertices.len() + 3 * overlay_draws),
                )
            }
        };
        let mut textured_draw_calls = blend_runs;
        let mut masked_draw_calls = 0;
        let mut alpha_coverage_draw_calls = 0;
        let mut blended_draw_calls = blend_runs;
        let world_draws = frame.draws.iter().filter(|draw| {
            direct_visibility_indices != Some(0)
                && !(indexed_blend_work.is_some() && draw.alpha == AlphaMode::Blend)
        });
        for draw in world_draws.chain(indexed_stream) {
            textured_draw_calls += usize::from(draw.raster_texture().is_some());
            match draw.alpha {
                AlphaMode::Opaque => {}
                AlphaMode::Mask => masked_draw_calls += 1,
                AlphaMode::Blend => blended_draw_calls += 1,
                AlphaMode::Coverage => {
                    masked_draw_calls += 1;
                    alpha_coverage_draw_calls += usize::from(anti_aliasing == AntiAliasing::Msaa4x);
                }
            }
        }
        let extra_fullscreen_draws = weighted_resolve + usize::from(fxaa);
        Self {
            passes,
            graph: None,
            draw_calls: draw_calls + extra_fullscreen_draws,
            vertices: vertices.map(|count| count + 3 * extra_fullscreen_draws),
            textured_draw_calls,
            masked_draw_calls,
            alpha_coverage_draw_calls,
            blended_draw_calls,
            local_lights: frame
                .lighting
                .map(|lighting| lighting.uniforms.local_light_count[0]),
            shadow_cascades,
            local_shadow_faces,
            fog_active: frame
                .lighting
                .is_some_and(|lighting| lighting.uniforms.fog.color_strength[3] > 0.0),
            height_fog_active: frame
                .lighting
                .is_some_and(|lighting| lighting.uses_height_fog()),
            bloom_active,
            grade_active: frame.lighting.is_some_and(|lighting| lighting.uses_grade()),
            ao_active,
            visibility_candidates,
            indexed_visibility: None,
            indexed_shadow_instances: indexed_shadow_work.map(|shadows| shadows.instances),
            indexed_blend_instances: indexed_blend_work.map(|work| work.instances),
            indexed_transparency,
            weighted_attachment_bytes,
            gpu_visibility,
            gpu_sampled,
            gpu_visibility_sampled: false,
            ascii_glyphs: false,
            motion_vectors: false,
        }
    }
}

#[derive(Default)]
pub(super) enum GpuDiagnostics {
    #[default]
    Dormant,
    Active(Box<ReadbackSlot>),
    Failed(Option<anyhow::Error>),
}

#[derive(Clone, Copy, Debug)]
pub struct ViewportGpuSample {
    pub id: u64,
    pub elapsed_ns: Option<f64>,
    /// Camera frustum survivors in the shared indirect instance list.
    pub visible_instances: Option<u32>,
}

impl GpuDiagnostics {
    pub(super) fn supported(&self, device: &wgpu::Device) -> bool {
        !matches!(self, Self::Failed(_)) && device.features().contains(FEATURES)
    }

    pub(super) fn start(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        visibility: bool,
    ) -> Option<&mut ReadbackSlot> {
        let timestamps = self.supported(device);
        if matches!(self, Self::Dormant) && (timestamps || visibility) {
            *self = match ReadbackSlot::new(device, queue, timestamps) {
                Ok(slot) => Self::Active(Box::new(slot)),
                Err(error) => Self::Failed(Some(error)),
            };
        }
        if let Self::Active(slot) = self
            && slot
                .pending
                .as_ref()
                .is_some_and(|pending| pending.id.is_none())
            && let Err(error) = slot.poll(device)
        {
            *self = Self::Failed(Some(error));
        }
        let Self::Active(slot) = self else {
            return None;
        };
        if slot.pending.is_some() || (slot.timestamps.is_none() && !visibility) {
            return None;
        }
        if let Some(timestamps) = &slot.timestamps {
            encoder.write_timestamp(&timestamps.queries, 0);
        }
        Some(slot)
    }

    pub(super) fn poll(&mut self, device: &wgpu::Device) -> Result<Option<ViewportGpuSample>> {
        let result = match self {
            Self::Active(slot) => slot.poll(device),
            Self::Failed(error) => error.take().map_or(Ok(None), Err),
            Self::Dormant => Ok(None),
        };
        if result.is_err() {
            *self = Self::Failed(None);
        }
        result
    }

    pub(super) fn is_pending(&self) -> bool {
        match self {
            Self::Active(slot) => slot.pending.is_some(),
            Self::Failed(error) => error.is_some(),
            Self::Dormant => false,
        }
    }

    pub(super) fn cancel(&mut self) {
        match self {
            Self::Active(slot) => {
                if let Some(pending) = &mut slot.pending {
                    // Keep the staging buffer reserved until its original map callback completes.
                    pending.id = None;
                }
            }
            Self::Failed(error) => *error = None,
            Self::Dormant => {}
        }
    }
}

pub(super) struct ReadbackSlot {
    timestamps: Option<Timestamps>,
    readback: wgpu::Buffer,
    pending: Option<Pending>,
}

struct Timestamps {
    queries: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    ns_per_tick: f64,
}

struct Pending {
    id: Option<u64>,
    visibility: bool,
    mapped: Receiver<Result<(), wgpu::BufferAsyncError>>,
}

impl Timestamps {
    fn new(device: &wgpu::Device, ns_per_tick: f64) -> Self {
        Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("Viewport timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Viewport timestamp resolve"),
                size: QUERY_BYTES,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            ns_per_tick,
        }
    }
}

impl ReadbackSlot {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, timestamps: bool) -> Result<Self> {
        let period = timestamps.then(|| f64::from(queue.get_timestamp_period()));
        ensure!(
            period.is_none_or(|ns| ns.is_finite() && ns > 0.0),
            "wgpu returned an invalid viewport timestamp period"
        );
        gpu_errors(device, "creating viewport GPU diagnostics", || Self {
            timestamps: period.map(|ns| Timestamps::new(device, ns)),
            readback: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Viewport diagnostics readback"),
                size: READBACK_BYTES,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            pending: None,
        })
    }

    pub(super) fn has_timestamps(&self) -> bool {
        self.timestamps.is_some()
    }

    pub(super) fn finish(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        id: u64,
        indirect: Option<&wgpu::Buffer>,
    ) {
        if let Some(timestamps) = &self.timestamps {
            encoder.write_timestamp(&timestamps.queries, 1);
            encoder.resolve_query_set(&timestamps.queries, 0..2, &timestamps.resolve, 0);
            encoder.copy_buffer_to_buffer(&timestamps.resolve, 0, &self.readback, 0, QUERY_BYTES);
        }
        if let Some(indirect) = indirect {
            // DrawIndexedIndirect's second word counts the shared frustum survivors.
            encoder.copy_buffer_to_buffer(
                indirect,
                COUNT_BYTES,
                &self.readback,
                QUERY_BYTES,
                COUNT_BYTES,
            );
        }
        let (sender, mapped) = mpsc::channel();
        encoder.map_buffer_on_submit(&self.readback, wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        self.pending = Some(Pending {
            id: Some(id),
            visibility: indirect.is_some(),
            mapped,
        });
    }

    fn poll(&mut self, device: &wgpu::Device) -> Result<Option<ViewportGpuSample>> {
        let Some(pending) = &self.pending else {
            return Ok(None);
        };
        recover_device_loss("Device::poll", || device.poll(wgpu::PollType::Poll))??;
        match pending.mapped.try_recv() {
            Err(TryRecvError::Empty) => return Ok(None),
            Err(error) => return Err(error).context("receiving viewport diagnostics map status"),
            Ok(result) => result.context("mapping viewport diagnostics")?,
        }
        let pending = self.pending.take().unwrap();
        let sample = recover_device_loss("Buffer::get_mapped_range", || {
            let mapped = self.readback.get_mapped_range(..);
            pending
                .id
                .map(|id| {
                    let elapsed_ns = self
                        .timestamps
                        .as_ref()
                        .map(|timestamps| {
                            let [start, end]: [u64; 2] =
                                bytemuck::pod_read_unaligned(&mapped[..QUERY_BYTES as usize]);
                            end.checked_sub(start)
                                .map(|ticks| ticks as f64 * timestamps.ns_per_tick)
                                .context("viewport timestamps went backwards")
                        })
                        .transpose()?;
                    Ok::<_, anyhow::Error>(ViewportGpuSample {
                        id,
                        elapsed_ns,
                        visible_instances: pending
                            .visibility
                            .then(|| bytemuck::pod_read_unaligned(&mapped[QUERY_BYTES as usize..])),
                    })
                })
                .transpose()
        })?;
        self.readback.unmap();
        sample
    }
}

fn recover_device_loss<T>(operation: &str, run: impl FnOnce() -> T) -> Result<T> {
    // wgpu 29 panics if poll loses the device or the completed mapping was destroyed with it.
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(value) => Ok(value),
        Err(payload) => {
            if let Some(message) = payload.downcast_ref::<String>()
                && message
                    .strip_prefix("Error in ")
                    .is_some_and(|error| error.starts_with(operation))
                && (message.contains("Parent device is lost")
                    || message.contains("has been destroyed"))
            {
                return Err(anyhow!("reading viewport diagnostics: {}", message.trim()));
            }
            resume_unwind(payload)
        }
    }
}
