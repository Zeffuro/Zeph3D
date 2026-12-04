use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};

use zeph_render_graph::{
    CompiledGraph, PassId, RenderGraph, ResourceId, ResourceKind, Transition, Usage,
};

use crate::{
    Extent, Frame, FrameOutput, IndexedFrameInputs, IndexedShadowInputs, RasterAa,
    VisibilityInputs, WeightedResource, motion_graph::add_motion_display,
    weighted_graph::WeightedAttachments,
};

use super::LightingInputs;

mod aliasing;
mod temporal;
use aliasing::disjoint_attachments;
use temporal::{Layers, TemporalImages, add_history, add_reprojection};

pub const HDR_TEMPORAL_RESOLVE_PASS: &str = "HDR temporal resolve";
pub const HDR_TEMPORAL_COMPOSE_PASS: &str = "HDR temporal composition";
pub const HDR_TEMPORAL_DEPTH_COPY_PASS: &str = "copy HDR temporal composition depth";
pub const HDR_TEMPORAL_LAYERS_PASS: &str = "draw HDR temporal layers";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightingStage {
    Upload,
    Cull,
    Shadow,
    LocalShadow,
    Radiance3d,
    Shade,
    WeightedAccumulation,
    WeightedResolve,
    ToneMap,
    Fxaa,
    Ascii,
    AsciiOverlay,
    Present,
    Readback,
    Bloom,
    Surface,
    RayShadowMask,
    TemporalResolve,
    TemporalCompose,
    TemporalDepthCopy,
    TemporalLayers,
    MotionReproject,
    MotionDisplay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightingResource {
    Shadow,
    LocalShadow,
    RadianceVertices,
    Hdr,
    MultisampledHdr,
    Weighted(WeightedResource),
    Depth,
    Environment,
    Output,
    FxaaSource,
    AsciiCells,
    Readback,
    Bloom,
    SurfacePosition,
    SurfaceDepth,
    RayShadowMask,
    TemporalPreviousColor,
    TemporalPreviousDepth,
    TemporalColor,
    TemporalCompositionDepth,
    IndexedMotion,
    MotionVectors,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LightingTemporal {
    Off,
    Resolve,
    IndexedMotion,
    MotionCamera,
    MotionStream,
    MotionIndexed,
}

impl LightingTemporal {
    pub(super) fn indexed(self) -> bool {
        matches!(self, Self::IndexedMotion | Self::MotionIndexed)
    }

    fn displays_motion(self) -> bool {
        matches!(
            self,
            Self::MotionCamera | Self::MotionStream | Self::MotionIndexed
        )
    }
}

impl From<bool> for LightingTemporal {
    fn from(temporal: bool) -> Self {
        if temporal { Self::Resolve } else { Self::Off }
    }
}

#[derive(Clone, Copy)]
pub enum HdrTemporalInputs {
    Camera,
    Stream,
    Indexed { upload_history: bool },
    Mixed { upload_history: bool },
}

pub struct LightingPlan {
    compiled: CompiledGraph,
    passes: Vec<(PassId, LightingStage)>,
    resources: Vec<(ResourceId, LightingResource)>,
    inputs: LightingInputs,
    resolves_msaa: bool,
    samples_opaque_ao_depth: bool,
    supports_screen_edges: bool,
    can_alias_ao_bloom: bool,
    can_alias_ao_depth_msaa: bool,
}

pub fn lighting_steps(
    offscreen: bool,
) -> impl Iterator<Item = (LightingStage, &'static [Transition])> {
    lighting_steps_for(offscreen, false)
}

pub fn lighting_steps_for(
    offscreen: bool,
    bloom: bool,
) -> impl Iterator<Item = (LightingStage, &'static [Transition])> {
    lighting_steps_for_effects(offscreen, bloom, false)
}

pub fn lighting_steps_for_effects(
    offscreen: bool,
    bloom: bool,
    ao: bool,
) -> impl Iterator<Item = (LightingStage, &'static [Transition])> {
    lighting_steps_for_passes(offscreen, bloom, ao, false)
}

pub fn lighting_steps_for_passes(
    offscreen: bool,
    bloom: bool,
    ao: bool,
    local_shadows: bool,
) -> impl Iterator<Item = (LightingStage, &'static [Transition])> {
    lighting_steps_for_temporal(offscreen, bloom, ao, local_shadows, false)
}

pub fn lighting_steps_for_temporal(
    offscreen: bool,
    bloom: bool,
    ao: bool,
    local_shadows: bool,
    temporal: bool,
) -> impl Iterator<Item = (LightingStage, &'static [Transition])> {
    lighting_steps_for_temporal_mode(offscreen, bloom, ao, local_shadows, temporal.into())
}

pub fn lighting_steps_for_temporal_mode(
    offscreen: bool,
    bloom: bool,
    ao: bool,
    local_shadows: bool,
    temporal: LightingTemporal,
) -> impl Iterator<Item = (LightingStage, &'static [Transition])> {
    plan(offscreen, bloom, ao, local_shadows, temporal).steps()
}

impl LightingPlan {
    pub fn uses_radiance_3d(&self) -> bool {
        self.passes
            .iter()
            .any(|&(_, stage)| stage == LightingStage::Radiance3d)
    }

    pub fn graph(&self) -> &CompiledGraph {
        &self.compiled
    }

    pub fn inputs(&self) -> LightingInputs {
        self.inputs
    }

    pub fn resolves_msaa(&self) -> bool {
        self.resolves_msaa
    }

    pub fn samples_opaque_ao_depth(&self) -> bool {
        self.samples_opaque_ao_depth
    }

    pub fn supports_screen_edges(&self) -> bool {
        self.supports_screen_edges
    }

    pub fn can_alias_ao_bloom(&self) -> bool {
        self.can_alias_ao_bloom
    }

    pub fn can_alias_ao_depth_msaa(&self) -> bool {
        self.can_alias_ao_depth_msaa
    }

    pub fn resource(&self, id: ResourceId) -> Option<LightingResource> {
        self.resources
            .iter()
            .find(|(resource, _)| *resource == id)
            .map(|(_, role)| *role)
    }

    pub fn steps(&self) -> impl Iterator<Item = (LightingStage, &[Transition])> {
        self.compiled.passes().iter().map(|pass| {
            let stage = self
                .passes
                .iter()
                .find(|(id, _)| *id == pass.id())
                .unwrap()
                .1;
            (stage, pass.transitions())
        })
    }
}

pub fn lighting_resource(offscreen: bool, id: ResourceId) -> Option<LightingResource> {
    lighting_resource_for(offscreen, false, id)
}

pub fn lighting_resource_for(
    offscreen: bool,
    bloom: bool,
    id: ResourceId,
) -> Option<LightingResource> {
    lighting_resource_for_effects(offscreen, bloom, false, id)
}

pub fn lighting_resource_for_effects(
    offscreen: bool,
    bloom: bool,
    ao: bool,
    id: ResourceId,
) -> Option<LightingResource> {
    lighting_resource_for_passes(offscreen, bloom, ao, false, id)
}

pub fn lighting_resource_for_passes(
    offscreen: bool,
    bloom: bool,
    ao: bool,
    local_shadows: bool,
    id: ResourceId,
) -> Option<LightingResource> {
    lighting_resource_for_temporal(offscreen, bloom, ao, local_shadows, false, id)
}

pub fn lighting_resource_for_temporal(
    offscreen: bool,
    bloom: bool,
    ao: bool,
    local_shadows: bool,
    temporal: bool,
    id: ResourceId,
) -> Option<LightingResource> {
    plan(offscreen, bloom, ao, local_shadows, temporal.into()).resource(id)
}

pub fn bloom_extent(extent: Extent) -> Extent {
    Extent {
        width: extent.width.div_ceil(4),
        height: extent.height.div_ceil(4),
    }
}

fn plan(
    offscreen: bool,
    bloom: bool,
    ao: bool,
    local_shadows: bool,
    mode: LightingTemporal,
) -> &'static LightingPlan {
    lighting_plan(
        FrameOutput::from_offscreen(offscreen),
        bloom,
        ao,
        local_shadows,
        mode,
    )
}

pub fn lighting_plan(
    destination: FrameOutput,
    bloom: bool,
    ao: bool,
    local_shadows: bool,
    mode: LightingTemporal,
) -> &'static LightingPlan {
    cached_plan(
        destination,
        LightingEffects {
            bloom,
            ao,
            local_shadows,
            opaque_ao_depth: false,
            radiance_3d: false,
        },
        mode,
        LightingInputs::default(),
        IndexedFrameInputs::default(),
        RasterAa::Off,
        Layers::None,
    )
}

pub fn lighting_plan_for_frame(
    destination: FrameOutput,
    frame: Frame<'_>,
    temporal: Option<HdrTemporalInputs>,
) -> &'static LightingPlan {
    lighting_plan_with_visibility(
        destination,
        frame,
        temporal,
        IndexedFrameInputs::default(),
        RasterAa::Off,
    )
}

pub fn lighting_plan_with_visibility(
    destination: FrameOutput,
    frame: Frame<'_>,
    temporal: Option<HdrTemporalInputs>,
    indexed: IndexedFrameInputs,
    aa: RasterAa,
) -> &'static LightingPlan {
    lighting_frame_plan(destination, frame, temporal, indexed, aa, false)
}

/// Use the AO surface depth for opaque shading with AA off. Callers must ensure
/// that the shaded geometry matches the AO depth pass.
pub fn lighting_plan_with_opaque_ao_depth(
    destination: FrameOutput,
    frame: Frame<'_>,
    indexed: IndexedFrameInputs,
) -> &'static LightingPlan {
    lighting_frame_plan(destination, frame, None, indexed, RasterAa::Off, true)
}

fn lighting_frame_plan(
    destination: FrameOutput,
    frame: Frame<'_>,
    temporal: Option<HdrTemporalInputs>,
    mut indexed: IndexedFrameInputs,
    aa: RasterAa,
    opaque_ao_depth: bool,
) -> &'static LightingPlan {
    let lighting = frame.lighting.expect("HDR graph requires a lighting frame");
    let ao = lighting.uses_ao();
    let opaque_ao_depth = opaque_ao_depth
        && ao
        && matches!(
            destination,
            FrameOutput::Surface | FrameOutput::Color | FrameOutput::Readback
        )
        && !indexed.weighted
        && !indexed.ray_shadows;
    indexed.ray_shadows &= ao && frame.visibility.is_some();
    let screen_edges =
        supports_screen_edges(destination, temporal.is_some()) && lighting.uses_screen_edges();
    let mode = match temporal {
        None => LightingTemporal::Off,
        Some(HdrTemporalInputs::Indexed { .. } | HdrTemporalInputs::Mixed { .. }) => {
            LightingTemporal::IndexedMotion
        }
        Some(_) => LightingTemporal::Resolve,
    };
    let layers = if temporal.is_some() && !indexed.weighted {
        Layers::for_frame(frame)
    } else {
        Layers::None
    };
    cached_plan(
        destination,
        LightingEffects {
            bloom: lighting.uses_bloom(),
            ao: ao || screen_edges,
            local_shadows: lighting.uses_local_shadows(),
            opaque_ao_depth,
            radiance_3d: frame.uses_3d_radiance(),
        },
        mode,
        LightingInputs::for_frame(frame, temporal),
        indexed,
        aa,
        layers,
    )
}

pub fn lighting_motion_plan(
    frame: Frame<'_>,
    temporal: HdrTemporalInputs,
    indexed: IndexedFrameInputs,
) -> &'static LightingPlan {
    let lighting = frame
        .lighting
        .expect("HDR motion graph requires a lighting frame");
    let mode = match temporal {
        HdrTemporalInputs::Camera => LightingTemporal::MotionCamera,
        HdrTemporalInputs::Stream => LightingTemporal::MotionStream,
        HdrTemporalInputs::Indexed { .. } | HdrTemporalInputs::Mixed { .. } => {
            LightingTemporal::MotionIndexed
        }
    };
    cached_plan(
        FrameOutput::Color,
        LightingEffects {
            bloom: false,
            ao: lighting.uses_ao(),
            local_shadows: lighting.uses_local_shadows(),
            opaque_ao_depth: false,
            radiance_3d: false,
        },
        mode,
        LightingInputs::for_frame(frame, Some(temporal)),
        indexed,
        RasterAa::Off,
        Layers::None,
    )
}

struct LightingEffects {
    bloom: bool,
    ao: bool,
    local_shadows: bool,
    opaque_ao_depth: bool,
    radiance_3d: bool,
}

fn supports_screen_edges(destination: FrameOutput, temporal: bool) -> bool {
    !temporal && !destination.is_ascii()
}

#[derive(PartialEq, Eq, Hash)]
enum OpaqueAoDepthKey {
    Stream(usize),
    Indexed(usize, usize),
}

fn cached_plan(
    destination: FrameOutput,
    LightingEffects {
        bloom,
        ao,
        local_shadows,
        opaque_ao_depth,
        radiance_3d,
    }: LightingEffects,
    mode: LightingTemporal,
    inputs: LightingInputs,
    mut indexed: IndexedFrameInputs,
    aa: RasterAa,
    layers: Layers,
) -> &'static LightingPlan {
    const DESTINATIONS: usize = 12 * FrameOutput::VARIANTS;
    const BASE: usize = 12 * DESTINATIONS;
    const STREAM_VARIANTS: usize = BASE * LightingInputs::VARIANTS;
    const INDEXED: usize = BASE * LightingInputs::INDEXED_VARIANTS * VisibilityInputs::VARIANTS;
    const EXTRA: usize = IndexedShadowInputs::VARIANTS * 6;
    type Slot = OnceLock<Box<LightingPlan>>;
    type RadiancePlanKey = (OpaqueAoDepthKey, bool, bool);
    static STREAM_PLANS: [Slot; STREAM_VARIANTS] = [const { OnceLock::new() }; STREAM_VARIANTS];
    static INDEXED_PLANS: [Slot; INDEXED] = [const { OnceLock::new() }; INDEXED];
    static EXTRA_PLANS: [OnceLock<Box<[Slot]>>; INDEXED] = [const { OnceLock::new() }; INDEXED];
    type SpecialIndexedKey = (usize, usize, bool);
    static SPECIAL_INDEXED_PLANS: OnceLock<
        Mutex<HashMap<SpecialIndexedKey, &'static LightingPlan>>,
    > = OnceLock::new();
    static OPAQUE_AO_DEPTH_PLANS: OnceLock<
        Mutex<HashMap<OpaqueAoDepthKey, &'static LightingPlan>>,
    > = OnceLock::new();
    static RADIANCE_PLANS: OnceLock<Mutex<HashMap<RadiancePlanKey, &'static LightingPlan>>> =
        OnceLock::new();
    let temporal = mode != LightingTemporal::Off;
    debug_assert!(aa == RasterAa::Off || !temporal);
    debug_assert!(
        !opaque_ao_depth
            || (ao
                && aa == RasterAa::Off
                && !temporal
                && !indexed.weighted
                && !indexed.ray_shadows)
    );
    indexed.ray_shadows &= ao && local_shadows && !mode.displays_motion() && aa != RasterAa::Msaa4x;
    let fxaa = aa == RasterAa::Fxaa;
    let resolves_msaa = aa == RasterAa::Msaa4x && !indexed.weighted;
    let indexed_motion = mode.indexed();
    let variant = match layers {
        Layers::None if aa == RasterAa::Off => mode as usize,
        Layers::None => LightingTemporal::MotionIndexed as usize + aa as usize,
        Layers::ReadOnly => 8 + 2 * usize::from(indexed_motion),
        Layers::CopyDepth => 9 + 2 * usize::from(indexed_motion),
    };
    let reuse_local_atlas = local_shadows && indexed.shadows.reuse_local_atlas;
    let base = DESTINATIONS * variant
        + 12 * destination as usize
        + 6 * usize::from(bloom)
        + 3 * usize::from(ao)
        + usize::from(local_shadows)
        + usize::from(reuse_local_atlas);
    debug_assert!(!indexed.blend_camera_uploaded);
    let build = || {
        let mut graph = RenderGraph::default();
        let shadow = graph.transient_resource("sun shadow map", ResourceKind::DepthTexture);
        let hdr = graph.transient_resource("linear HDR", ResourceKind::ColorTexture);
        let depth = if temporal {
            graph.import_resource(
                "current jittered HDR depth",
                ResourceKind::DepthTexture,
                None,
            )
        } else {
            let label = match (destination.is_ascii(), aa.multisampled_depth()) {
                (true, true) => "ASCII multisampled cell depth",
                (true, false) => "ASCII cell depth",
                (false, true) => "multisampled camera depth",
                (false, false) => "camera depth",
            };
            graph.transient_resource(label, ResourceKind::DepthTexture)
        };
        let environment = graph.import_resource(
            "environment",
            ResourceKind::ColorTexture,
            Some(Usage::Sampled),
        );
        let (output, display) = destination.graph_colors(&mut graph, "offscreen sRGB");
        let overlay_stage = if destination.is_ascii() {
            LightingStage::AsciiOverlay
        } else if fxaa {
            LightingStage::Fxaa
        } else {
            LightingStage::ToneMap
        };
        let (upload, buffers) = inputs.attach(&mut graph, mode, indexed, overlay_stage);
        let mut passes: Vec<_> = upload
            .map(|pass| (pass, LightingStage::Upload))
            .into_iter()
            .collect();
        if let Some(cull) = buffers.visibility.cull(&mut graph) {
            passes.push((cull, LightingStage::Cull));
        }
        let shadow_pass = graph.add_pass(
            "render shadows",
            &buffers.reads(LightingStage::Shadow, mode),
            &[(shadow, Usage::DepthAttachment)],
        );
        passes.push((shadow_pass, LightingStage::Shadow));
        let mut resources = vec![
            (shadow, LightingResource::Shadow),
            (hdr, LightingResource::Hdr),
            (depth, LightingResource::Depth),
            (environment, LightingResource::Environment),
            (display, LightingResource::Output),
        ];
        let mut shade_inputs = vec![(shadow, Usage::Sampled), (environment, Usage::Sampled)];
        if local_shadows {
            let atlas = if reuse_local_atlas {
                graph.import_resource(
                    "cached local shadow atlas",
                    ResourceKind::DepthTexture,
                    Some(Usage::Sampled),
                )
            } else {
                let atlas =
                    graph.transient_resource("local shadow atlas", ResourceKind::DepthTexture);
                let pass = graph.add_pass(
                    "render local shadows",
                    &buffers.reads(LightingStage::LocalShadow, mode),
                    &[(atlas, Usage::DepthAttachment)],
                );
                passes.push((pass, LightingStage::LocalShadow));
                atlas
            };
            resources.push((atlas, LightingResource::LocalShadow));
            shade_inputs.push((atlas, Usage::Sampled));
        }
        if ao {
            let positions = graph.transient_resource("AO positions", ResourceKind::ColorTexture);
            let surface_depth = graph.transient_resource("AO depth", ResourceKind::DepthTexture);
            let surface = graph.add_pass(
                "record visible HDR surfaces",
                &buffers.reads(LightingStage::Surface, mode),
                &[
                    (positions, Usage::ColorAttachment),
                    (surface_depth, Usage::DepthAttachment),
                ],
            );
            passes.push((surface, LightingStage::Surface));
            resources.extend([
                (positions, LightingResource::SurfacePosition),
                (surface_depth, LightingResource::SurfaceDepth),
            ]);
            shade_inputs.push((positions, Usage::Sampled));
            if opaque_ao_depth {
                shade_inputs.push((surface_depth, Usage::Sampled));
            }
            if indexed.ray_shadows {
                let mask =
                    graph.transient_resource("local ray shadow mask", ResourceKind::ColorTexture);
                let pass = graph.add_pass(
                    "trace local ray shadow mask",
                    &[(surface_depth, Usage::Sampled)],
                    &[(mask, Usage::StorageWrite)],
                );
                passes.push((pass, LightingStage::RayShadowMask));
                resources.push((mask, LightingResource::RayShadowMask));
                shade_inputs.push((mask, Usage::Sampled));
            }
        }
        let previous_depth = temporal.then(|| {
            graph.import_resource(
                "previous jittered HDR depth",
                ResourceKind::DepthTexture,
                Some(Usage::Sampled),
            )
        });
        let motion = indexed_motion
            .then(|| graph.transient_resource("indexed HDR motion", ResourceKind::ColorTexture));
        let weighted = indexed
            .weighted
            .then(|| WeightedAttachments::new(&mut graph));
        let opaque = weighted.map_or(hdr, |targets| targets.opaque);
        let mut shade_outputs = vec![
            (depth, Usage::DepthAttachment),
            (if temporal { hdr } else { opaque }, Usage::ColorAttachment),
        ];
        if resolves_msaa {
            let multisampled =
                graph.transient_resource("multisampled linear HDR", ResourceKind::ColorTexture);
            shade_outputs[1].1 = Usage::ResolveDestination;
            shade_outputs.push((multisampled, Usage::ColorAttachment));
            resources.push((multisampled, LightingResource::MultisampledHdr));
        }
        if let Some(motion) = motion {
            shade_inputs.push((previous_depth.unwrap(), Usage::Sampled));
            shade_outputs.push((motion, Usage::ColorAttachment));
            resources.push((motion, LightingResource::IndexedMotion));
        }
        let mut shade_reads = buffers.reads(LightingStage::Shade, mode);
        if radiance_3d {
            let vertices =
                graph.import_resource("3D radiance vertex lighting", ResourceKind::Buffer, None);
            let pass = graph.add_pass(
                "resolve 3D radiance",
                &[],
                &[(vertices, Usage::StorageWrite)],
            );
            resources.push((vertices, LightingResource::RadianceVertices));
            passes.push((pass, LightingStage::Radiance3d));
            let usage = if indexed == IndexedFrameInputs::default() {
                Usage::Vertex
            } else {
                Usage::StorageRead
            };
            shade_reads.push((vertices, usage));
        }
        shade_reads.extend_from_slice(&shade_inputs);
        let shade_pass = graph.add_pass("shade in linear HDR", &shade_reads, &shade_outputs);
        if motion.is_some() {
            shade_inputs.pop();
        }
        passes.push((shade_pass, LightingStage::Shade));
        if let Some(previous_depth) = previous_depth {
            let mut section = temporal::Section {
                graph: &mut graph,
                passes: &mut passes,
                resources: &mut resources,
            };
            section
                .resources
                .push((previous_depth, LightingResource::TemporalPreviousDepth));
            let layer_depth = section.copy_depth(depth, layers);
            let motion = motion.unwrap_or_else(|| {
                let streamed = if mode.displays_motion() {
                    mode == LightingTemporal::MotionStream
                } else {
                    inputs.streams_velocity()
                };
                add_reprojection(
                    &mut section,
                    &buffers,
                    mode,
                    streamed,
                    (depth, previous_depth),
                )
            });
            if mode.displays_motion() {
                let pass = add_motion_display(&mut graph, motion, Some(depth), output);
                passes.push((pass, LightingStage::MotionDisplay));
                return Box::new(LightingPlan {
                    compiled: graph.compile(display).expect("valid HDR motion graph"),
                    passes,
                    resources,
                    inputs,
                    resolves_msaa,
                    samples_opaque_ao_depth: false,
                    supports_screen_edges: false,
                    can_alias_ao_bloom: false,
                    can_alias_ao_depth_msaa: false,
                });
            }
            add_history(
                &mut section,
                &buffers,
                mode,
                TemporalImages {
                    hdr,
                    motion,
                    opaque,
                    layer_depth,
                },
                layers,
                &shade_inputs,
            );
        }
        if let Some(targets) = weighted {
            let mut reads = buffers.reads(LightingStage::WeightedAccumulation, mode);
            reads.extend(shade_inputs);
            let (accumulate, resolve) = targets.add_passes(&mut graph, reads, depth, hdr);
            passes.extend([
                (accumulate, LightingStage::WeightedAccumulation),
                (resolve, LightingStage::WeightedResolve),
            ]);
            resources.extend(
                targets
                    .resources()
                    .map(|(id, kind)| (id, LightingResource::Weighted(kind))),
            );
        }
        let mut tonemap_inputs = vec![(hdr, Usage::Sampled), (shadow, Usage::Sampled)];
        if bloom {
            let glow =
                graph.transient_resource("quarter-resolution bloom", ResourceKind::ColorTexture);
            let mut bloom_reads = buffers.reads(LightingStage::Bloom, mode);
            bloom_reads.push((hdr, Usage::Sampled));
            let bloom_pass = graph.add_pass(
                "prefilter and blur HDR highlights",
                &bloom_reads,
                &[(glow, Usage::ColorAttachment)],
            );
            passes.push((bloom_pass, LightingStage::Bloom));
            resources.push((glow, LightingResource::Bloom));
            tonemap_inputs.push((glow, Usage::Sampled));
        }
        tonemap_inputs.extend(buffers.reads(LightingStage::ToneMap, mode));
        let fxaa_source = fxaa.then(|| {
            let source = graph
                .transient_resource("unfiltered tone-mapped color", ResourceKind::ColorTexture);
            resources.push((source, LightingResource::FxaaSource));
            source
        });
        let tonemap_pass = graph.add_pass(
            "resolve exposure and tone map",
            &tonemap_inputs,
            &[(fxaa_source.unwrap_or(output), Usage::ColorAttachment)],
        );
        passes.push((tonemap_pass, LightingStage::ToneMap));
        if let Some(source) = fxaa_source {
            let mut reads = buffers.reads(LightingStage::Fxaa, mode);
            reads.push((source, Usage::Sampled));
            let pass = graph.add_pass("FXAA", &reads, &[(output, Usage::ColorAttachment)]);
            passes.push((pass, LightingStage::Fxaa));
        }
        if let Some(ascii) = destination.add_ascii(&mut graph, output, depth, display) {
            passes.push((ascii, LightingStage::Ascii));
            resources.push((output, LightingResource::AsciiCells));
            if inputs.has_overlay() {
                let reads = buffers.reads(LightingStage::AsciiOverlay, mode);
                let pass = graph.add_pass(
                    "full-resolution HDR screen overlays",
                    &reads,
                    &[(display, Usage::ColorAttachment)],
                );
                passes.push((pass, LightingStage::AsciiOverlay));
            }
        }
        let result = match destination {
            FrameOutput::Readback
            | FrameOutput::AsciiReadback
            | FrameOutput::AsciiDepthReadback => {
                let readback = graph.transient_resource("readback", ResourceKind::Buffer);
                let last = graph.add_pass(
                    "readback",
                    &[(display, Usage::TransferSource)],
                    &[(readback, Usage::TransferDestination)],
                );
                passes.push((last, LightingStage::Readback));
                resources.push((readback, LightingResource::Readback));
                readback
            }
            FrameOutput::Surface | FrameOutput::AsciiSurface | FrameOutput::AsciiDepthSurface => {
                let last = graph.add_pass("present", &[(display, Usage::Present)], &[]);
                passes.push((last, LightingStage::Present));
                display
            }
            FrameOutput::Color | FrameOutput::AsciiColor | FrameOutput::AsciiDepthColor => display,
        };
        let compiled = graph.compile(result).expect("valid lighting pass graph");
        let can_alias_ao_bloom = bloom
            && ao
            && disjoint_attachments(
                &compiled,
                &resources,
                (LightingResource::SurfacePosition, Usage::ColorAttachment),
                (LightingResource::Bloom, Usage::ColorAttachment),
            );
        let can_alias_ao_depth_msaa = ao
            && resolves_msaa
            && disjoint_attachments(
                &compiled,
                &resources,
                (LightingResource::SurfaceDepth, Usage::DepthAttachment),
                (LightingResource::MultisampledHdr, Usage::ColorAttachment),
            );
        Box::new(LightingPlan {
            compiled,
            passes,
            resources,
            inputs,
            resolves_msaa,
            samples_opaque_ao_depth: opaque_ao_depth,
            supports_screen_edges: supports_screen_edges(destination, temporal),
            can_alias_ao_bloom,
            can_alias_ao_depth_msaa,
        })
    };
    let opaque_ao_depth_plan = |key| {
        *OPAQUE_AO_DEPTH_PLANS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap()
            .entry(key)
            .or_insert_with(|| Box::leak(build()))
    };
    if indexed == IndexedFrameInputs::default() {
        let stream_key = base + BASE * inputs.index();
        return if radiance_3d {
            RADIANCE_PLANS
                .get_or_init(Mutex::default)
                .lock()
                .unwrap()
                .entry((OpaqueAoDepthKey::Stream(stream_key), opaque_ao_depth, false))
                .or_insert_with(|| Box::leak(build()))
        } else if opaque_ao_depth {
            opaque_ao_depth_plan(OpaqueAoDepthKey::Stream(stream_key))
        } else {
            STREAM_PLANS[stream_key].get_or_init(build)
        };
    }
    let camera_key = BASE
        * (LightingInputs::INDEXED_VARIANTS * indexed.camera.index() + inputs.indexed_key())
        + base;
    let extra = indexed.shadows.key() * 6 + indexed.blend_key() + EXTRA * inputs.indexed_flat_key();
    let graph_key = camera_key + INDEXED * usize::from(inputs.has_world_layers());
    if radiance_3d {
        return RADIANCE_PLANS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap()
            .entry((
                OpaqueAoDepthKey::Indexed(graph_key, extra),
                opaque_ao_depth,
                indexed.ray_shadows,
            ))
            .or_insert_with(|| Box::leak(build()));
    }
    if opaque_ao_depth {
        return opaque_ao_depth_plan(OpaqueAoDepthKey::Indexed(graph_key, extra));
    }
    if indexed.ray_shadows || inputs.has_world_layers() {
        return SPECIAL_INDEXED_PLANS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap()
            .entry((graph_key, extra, indexed.ray_shadows))
            .or_insert_with(|| Box::leak(build()));
    }
    let slot = if extra == 0 {
        &INDEXED_PLANS[camera_key]
    } else {
        let row = EXTRA_PLANS[camera_key].get_or_init(|| {
            std::iter::repeat_with(OnceLock::new)
                .take(3 * EXTRA)
                .collect()
        });
        &row[extra]
    };
    slot.get_or_init(build)
}

#[cfg(test)]
mod ray_shadow_tests;
#[cfg(test)]
mod tests;
