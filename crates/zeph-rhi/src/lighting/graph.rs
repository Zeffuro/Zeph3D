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
    Shade,
    WeightedAccumulation,
    WeightedResolve,
    ToneMap,
    Fxaa,
    Ascii,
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
}

pub struct LightingPlan {
    compiled: CompiledGraph,
    passes: Vec<(PassId, LightingStage)>,
    resources: Vec<(ResourceId, LightingResource)>,
    inputs: LightingInputs,
    resolves_msaa: bool,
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
    pub fn graph(&self) -> &CompiledGraph {
        &self.compiled
    }

    pub fn inputs(&self) -> LightingInputs {
        self.inputs
    }

    pub fn resolves_msaa(&self) -> bool {
        self.resolves_msaa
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
        (bloom, ao, local_shadows),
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
    mut indexed: IndexedFrameInputs,
    aa: RasterAa,
) -> &'static LightingPlan {
    let lighting = frame.lighting.expect("HDR graph requires a lighting frame");
    indexed.ray_shadows &= frame.visibility.is_some();
    let mode = match temporal {
        None => LightingTemporal::Off,
        Some(HdrTemporalInputs::Indexed { .. }) => LightingTemporal::IndexedMotion,
        Some(_) => LightingTemporal::Resolve,
    };
    let layers = if temporal.is_some() && !indexed.weighted {
        Layers::for_frame(frame)
    } else {
        Layers::None
    };
    cached_plan(
        destination,
        (
            lighting.uses_bloom(),
            lighting.uses_ao(),
            lighting.uses_local_shadows(),
        ),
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
        HdrTemporalInputs::Indexed { .. } => LightingTemporal::MotionIndexed,
    };
    cached_plan(
        FrameOutput::Color,
        (false, lighting.uses_ao(), lighting.uses_local_shadows()),
        mode,
        LightingInputs::for_frame(frame, Some(temporal)),
        indexed,
        RasterAa::Off,
        Layers::None,
    )
}

fn cached_plan(
    destination: FrameOutput,
    (bloom, ao, local_shadows): (bool, bool, bool),
    mode: LightingTemporal,
    inputs: LightingInputs,
    mut indexed: IndexedFrameInputs,
    aa: RasterAa,
    layers: Layers,
) -> &'static LightingPlan {
    const DESTINATIONS: usize = 12 * FrameOutput::VARIANTS;
    const BASE: usize = 12 * DESTINATIONS;
    const STREAM_VARIANTS: usize = BASE * LightingInputs::VARIANTS;
    const INDEXED: usize = BASE * 2 * VisibilityInputs::VARIANTS;
    const EXTRA: usize = IndexedShadowInputs::VARIANTS * 6;
    type Slot = OnceLock<Box<LightingPlan>>;
    static STREAM_PLANS: [Slot; STREAM_VARIANTS] = [const { OnceLock::new() }; STREAM_VARIANTS];
    static INDEXED_PLANS: [Slot; INDEXED] = [const { OnceLock::new() }; INDEXED];
    static EXTRA_PLANS: [OnceLock<Box<[Slot]>>; INDEXED] = [const { OnceLock::new() }; INDEXED];
    static RAY_PLANS: OnceLock<Mutex<HashMap<(usize, usize), &'static LightingPlan>>> =
        OnceLock::new();
    let temporal = mode != LightingTemporal::Off;
    debug_assert!(aa == RasterAa::Off || !temporal);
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
        let (upload, buffers) = inputs.attach(&mut graph, mode, indexed, fxaa);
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
                "record visible surfaces for ambient occlusion",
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
            can_alias_ao_bloom,
            can_alias_ao_depth_msaa,
        })
    };
    if indexed == IndexedFrameInputs::default() {
        return STREAM_PLANS[base + BASE * inputs.index()].get_or_init(build);
    }
    let camera_key = BASE * (2 * indexed.camera.index() + inputs.indexed_key()) + base;
    let extra = indexed.shadows.key() * 6 + indexed.blend_key();
    if indexed.ray_shadows {
        return RAY_PLANS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap()
            .entry((camera_key, extra))
            .or_insert_with(|| Box::leak(build()));
    }
    let slot = if extra == 0 {
        &INDEXED_PLANS[camera_key]
    } else {
        let row = EXTRA_PLANS[camera_key]
            .get_or_init(|| std::iter::repeat_with(OnceLock::new).take(EXTRA).collect());
        &row[extra]
    };
    slot.get_or_init(build)
}

#[cfg(test)]
mod ray_shadow_tests;
#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;

    #[test]
    fn streamed_motion_plan_uses_read_only_depth_without_frame_inputs() {
        let plan = lighting_plan(
            FrameOutput::Color,
            false,
            false,
            false,
            LightingTemporal::MotionStream,
        );
        let (_, accesses) = plan
            .steps()
            .find(|(stage, _)| *stage == LightingStage::MotionReproject)
            .unwrap();
        assert!(accesses.iter().any(|access| {
            plan.resource(access.resource) == Some(LightingResource::Depth)
                && access.after == Usage::DepthTest
        }));
    }

    #[test]
    fn hdr_input_upload_separates_flat_fetch_from_tone_map_overlay() -> anyhow::Result<()> {
        use crate::{
            AlphaMode, Draw, DrawTexture, LightingFrame, LightingUniforms, LightingVertex, Vertex,
        };

        let flat = [LightingVertex {
            normal: [0.0, 0.0, 1.0],
            ..Default::default()
        }; 3];
        let overlays = [Vertex {
            clip_position: [0.0, 0.0, 0.5, 1.0],
            color: [1.0; 4],
            ..Default::default()
        }; 3];
        let draws = [Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: Some(DrawTexture::ScreenOverlay(None)),
            alpha: AlphaMode::Opaque,
        }];
        let mut uniforms = LightingUniforms::zeroed();
        uniforms.sun[2] = 1.0;
        let mut frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &overlays,
            material_details: &[],
            material_uvs: &[],
            draws: &draws,
            lighting: Some(LightingFrame {
                vertices: &flat,
                uniforms,
                environment: None,
            }),
            visibility: None,
        };
        frame.validate()?;
        let graph =
            lighting_plan_for_frame(FrameOutput::Color, frame, Some(HdrTemporalInputs::Stream))
                .graph();
        let upload = &graph.passes()[0];
        assert_eq!(upload.name(), "upload HDR frame inputs");
        let [
            (scene, Usage::Upload),
            (flat, Usage::Upload),
            (overlay, Usage::Upload),
            (settings, Usage::Upload),
            (motion, Usage::Upload),
        ] = upload.writes()
        else {
            panic!("expected lighting, flat and overlay uploads");
        };
        for title in [
            "render shadows",
            "shade in linear HDR",
            "raster HDR motion vectors",
        ] {
            let pass = graph
                .passes()
                .iter()
                .find(|pass| pass.name() == title)
                .unwrap();
            assert!(pass.reads().contains(&(*scene, Usage::Uniform)));
            assert!(pass.reads().contains(&(*flat, Usage::Vertex)));
            assert!(!pass.reads().contains(&(*overlay, Usage::Vertex)));
            assert_eq!(
                pass.reads().contains(&(*settings, Usage::Uniform)),
                title == "raster HDR motion vectors"
            );
            assert_eq!(
                pass.reads().contains(&(*motion, Usage::Vertex)),
                title == "raster HDR motion vectors"
            );
        }
        let tone_map = graph.passes().last().unwrap();
        assert_eq!(tone_map.name(), "resolve exposure and tone map");
        assert!(tone_map.transitions().contains(&Transition {
            resource: *overlay,
            before: Some(Usage::Upload),
            after: Usage::Vertex
        }));
        assert!(!tone_map.reads().contains(&(*flat, Usage::Vertex)));

        frame.lighting.as_mut().unwrap().uniforms.settings[2] = 9.0;
        let graph = lighting_plan_for_frame(FrameOutput::Color, frame, None).graph();
        assert_eq!(graph.passes()[0].writes().len(), 2);
        Ok(())
    }

    #[test]
    fn indexed_temporal_resolve_samples_velocity_from_hdr_shade() {
        let mode = LightingTemporal::IndexedMotion;
        let plan = plan(false, true, true, true, mode);
        let &(motion, _) = plan
            .resources
            .iter()
            .find(|(_, role)| *role == LightingResource::IndexedMotion)
            .unwrap();
        let stages: Vec<_> =
            lighting_steps_for_temporal_mode(false, true, true, true, mode).collect();
        let (_, shade) = stages
            .iter()
            .find(|(stage, _)| *stage == LightingStage::Shade)
            .unwrap();
        assert!(shade.contains(&Transition {
            resource: motion,
            before: None,
            after: Usage::ColorAttachment,
        }));
        let (_, resolve) = stages
            .iter()
            .find(|(stage, _)| *stage == LightingStage::TemporalResolve)
            .unwrap();
        assert!(resolve.contains(&Transition {
            resource: motion,
            before: Some(Usage::ColorAttachment),
            after: Usage::Sampled,
        }));
    }

    #[test]
    fn temporal_history_accumulates_hdr_before_transparency_and_bloom() {
        use LightingStage::*;
        let stages: Vec<_> = lighting_steps_for_temporal(true, true, true, true, true).collect();
        assert_eq!(
            stages.iter().map(|(stage, _)| *stage).collect::<Vec<_>>(),
            [
                Shadow,
                LocalShadow,
                Surface,
                Shade,
                MotionReproject,
                TemporalResolve,
                TemporalCompose,
                Bloom,
                ToneMap,
                Readback
            ]
        );
        use LightingResource::{Depth, Hdr, TemporalColor};
        use Usage::{ColorAttachment, DepthAttachment, Sampled};
        for (stage, role, before, after) in [
            (TemporalResolve, Hdr, ColorAttachment, Sampled),
            (MotionReproject, Depth, DepthAttachment, Sampled),
            (TemporalCompose, TemporalColor, ColorAttachment, Sampled),
            (TemporalCompose, Hdr, Sampled, ColorAttachment),
            (Bloom, Hdr, ColorAttachment, Sampled),
        ] {
            let (_, transitions) = stages
                .iter()
                .find(|(candidate, _)| *candidate == stage)
                .unwrap();
            assert!(transitions.iter().any(|change| {
                lighting_resource_for_temporal(true, true, true, true, true, change.resource)
                    == Some(role)
                    && change.before == Some(before)
                    && change.after == after
            }));
        }
    }

    #[test]
    fn local_shadow_atlas_is_rendered_before_sampling_for_each_graph_variant() {
        for offscreen in [false, true] {
            for bloom in [false, true] {
                for ao in [false, true] {
                    let stages =
                        lighting_steps_for_passes(offscreen, bloom, ao, true).collect::<Vec<_>>();
                    assert_eq!(stages[0].0, LightingStage::Shadow);
                    assert_eq!(stages[1].0, LightingStage::LocalShadow);
                    let resource = stages[1]
                        .1
                        .iter()
                        .find(|transition| transition.after == Usage::DepthAttachment)
                        .unwrap()
                        .resource;
                    assert_eq!(
                        lighting_resource_for_passes(offscreen, bloom, ao, true, resource),
                        Some(LightingResource::LocalShadow),
                    );
                    let (_, changes) = stages
                        .iter()
                        .find(|(stage, _)| *stage == LightingStage::Shade)
                        .unwrap();
                    assert!(changes.contains(&Transition {
                        resource,
                        before: Some(Usage::DepthAttachment),
                        after: Usage::Sampled,
                    }));
                }
            }
        }
    }

    #[test]
    fn cached_local_shadow_atlas_is_imported_only_for_sampling() -> anyhow::Result<()> {
        use crate::{LightingFrame, LightingUniforms, VisibilityFrame, VisibilityView};

        let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
        let mut uniforms = LightingUniforms::zeroed();
        uniforms.local_shadows.counts[0] = 1;
        let frame = Frame {
            clear: [0.; 4],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: Some(LightingFrame {
                uniforms,
                vertices: &[],
                environment: None,
            }),
            visibility: Some(VisibilityFrame::new(VisibilityView::new(identity)?, &[])),
        };
        let mut indexed = IndexedFrameInputs::default();
        indexed.shadows.reuse_local_atlas();
        let plan = lighting_plan_with_visibility(
            FrameOutput::Readback,
            frame,
            None,
            indexed,
            RasterAa::Off,
        );
        assert!(
            !plan
                .steps()
                .any(|(stage, _)| stage == LightingStage::LocalShadow)
        );
        let atlas = plan
            .graph()
            .resources()
            .find(|resource| plan.resource(resource.id()) == Some(LightingResource::LocalShadow))
            .unwrap();
        assert_eq!(atlas.initial_usage(), Some(Usage::Sampled));
        assert!(
            plan.steps()
                .flat_map(|(_, transitions)| transitions)
                .all(|transition| transition.resource != atlas.id())
        );
        Ok(())
    }
}
