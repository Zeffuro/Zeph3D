use std::sync::OnceLock;

use zeph_render_graph::{
    CompiledGraph, PassId, RenderGraph, ResourceId, ResourceKind, Transition, Usage,
};

use crate::{
    Frame, IndexedFrameInputs, VertexStreams, VisibilityInputs, WeightedResource, ascii,
    weighted_graph::WeightedAttachments,
};

#[cfg(test)]
mod ascii_tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PresentationStage {
    Cull,
    Draw,
    Present,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OffscreenStage {
    Cull,
    Draw,
    Readback,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FrameOutput {
    Surface,
    Readback,
    Color,
    AsciiSurface,
    AsciiColor,
    AsciiReadback,
    AsciiDepthSurface,
    AsciiDepthColor,
    AsciiDepthReadback,
}

impl FrameOutput {
    pub(crate) const VARIANTS: usize = Self::AsciiDepthReadback as usize + 1;

    pub fn ascii(self, source: ascii::Source) -> Self {
        match (self, source) {
            (Self::Surface | Self::AsciiSurface | Self::AsciiDepthSurface, source) => {
                match source {
                    ascii::Source::Color | ascii::Source::Contour => Self::AsciiSurface,
                    ascii::Source::Depth => Self::AsciiDepthSurface,
                }
            }
            (Self::Color | Self::AsciiColor | Self::AsciiDepthColor, source) => match source {
                ascii::Source::Color | ascii::Source::Contour => Self::AsciiColor,
                ascii::Source::Depth => Self::AsciiDepthColor,
            },
            (Self::Readback | Self::AsciiReadback | Self::AsciiDepthReadback, source) => {
                match source {
                    ascii::Source::Color | ascii::Source::Contour => Self::AsciiReadback,
                    ascii::Source::Depth => Self::AsciiDepthReadback,
                }
            }
        }
    }

    pub fn samples_ascii_depth(self) -> bool {
        matches!(
            self,
            Self::AsciiDepthSurface | Self::AsciiDepthColor | Self::AsciiDepthReadback
        )
    }

    pub(crate) fn from_offscreen(offscreen: bool) -> Self {
        if offscreen {
            Self::Readback
        } else {
            Self::Surface
        }
    }

    pub(crate) fn is_ascii(self) -> bool {
        matches!(
            self,
            Self::AsciiSurface | Self::AsciiColor | Self::AsciiReadback
        ) || self.samples_ascii_depth()
    }

    pub(crate) fn graph_colors(
        self,
        graph: &mut RenderGraph,
        readback_name: &str,
    ) -> (ResourceId, ResourceId) {
        let output = match self {
            Self::Readback | Self::AsciiReadback | Self::AsciiDepthReadback => {
                graph.transient_resource(readback_name, ResourceKind::ColorTexture)
            }
            Self::Surface | Self::AsciiSurface | Self::AsciiDepthSurface => {
                graph.import_resource("surface", ResourceKind::Surface, None)
            }
            Self::Color | Self::AsciiColor | Self::AsciiDepthColor => {
                graph.import_resource("color target", ResourceKind::ColorTexture, None)
            }
        };
        let scene = if self.is_ascii() {
            graph.transient_resource("ASCII cell color", ResourceKind::ColorTexture)
        } else {
            output
        };
        (scene, output)
    }

    pub(crate) fn add_ascii(
        self,
        graph: &mut RenderGraph,
        cells: ResourceId,
        depth: ResourceId,
        output: ResourceId,
    ) -> Option<PassId> {
        self.is_ascii().then(|| {
            let glyphs = graph.import_resource(
                "ASCII glyph rows",
                ResourceKind::Buffer,
                Some(Usage::Uniform),
            );
            let mut reads = vec![(cells, Usage::Sampled), (glyphs, Usage::Uniform)];
            if self.samples_ascii_depth() {
                reads.push((depth, Usage::Sampled));
            }
            graph.add_pass(
                "ASCII glyph resolve",
                &reads,
                &[(output, Usage::ColorAttachment)],
            )
        })
    }
}

pub struct RasterPlan {
    graph: CompiledGraph,
    upload: Option<PassId>,
    streams: VertexStreams,
    cull: Option<PassId>,
    draw: PassId,
    fxaa: Option<PassId>,
    overlay: Option<PassId>,
    premultiply: Option<PassId>,
    ascii: Option<PassId>,
    ascii_overlay: Option<PassId>,
    ascii_cells: Option<ResourceId>,
    ascii_depth: Option<ResourceId>,
    fxaa_source: Option<ResourceId>,
    multisampled_color: Option<ResourceId>,
    weighted: Option<(WeightedAttachments, PassId, PassId)>,
}

pub fn presentation_steps(
    textured: bool,
    visibility: bool,
) -> impl Iterator<Item = (PresentationStage, &'static [Transition])> {
    raster_plan(textured, visibility, FrameOutput::Surface)
        .steps()
        .map(|(stage, transitions)| {
            let stage = match stage {
                RasterStage::Upload => unreachable!("legacy raster plan has no stream uploads"),
                RasterStage::Cull => PresentationStage::Cull,
                RasterStage::Draw => PresentationStage::Draw,
                RasterStage::Fxaa
                | RasterStage::Overlay
                | RasterStage::Premultiply
                | RasterStage::Ascii
                | RasterStage::AsciiOverlay
                | RasterStage::WeightedAccumulation
                | RasterStage::WeightedResolve => {
                    unreachable!("legacy raster plan has no post-processing")
                }
                RasterStage::Output => PresentationStage::Present,
            };
            (stage, transitions)
        })
}

pub fn offscreen_steps(
    textured: bool,
    visibility: bool,
) -> impl Iterator<Item = (OffscreenStage, &'static [Transition])> {
    raster_plan(textured, visibility, FrameOutput::Readback)
        .steps()
        .map(|(stage, transitions)| {
            let stage = match stage {
                RasterStage::Upload => unreachable!("legacy raster plan has no stream uploads"),
                RasterStage::Cull => OffscreenStage::Cull,
                RasterStage::Draw => OffscreenStage::Draw,
                RasterStage::Fxaa
                | RasterStage::Overlay
                | RasterStage::Premultiply
                | RasterStage::Ascii
                | RasterStage::AsciiOverlay
                | RasterStage::WeightedAccumulation
                | RasterStage::WeightedResolve => {
                    unreachable!("legacy raster plan has no post-processing")
                }
                RasterStage::Output => OffscreenStage::Readback,
            };
            (stage, transitions)
        })
}

pub enum RasterStage {
    Upload,
    Cull,
    Draw,
    WeightedAccumulation,
    WeightedResolve,
    Fxaa,
    Overlay,
    Premultiply,
    Ascii,
    AsciiOverlay,
    Output,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RasterAa {
    Off,
    Fxaa,
    Msaa4x,
}

impl RasterAa {
    pub fn new(mode: crate::AntiAliasing) -> Self {
        match mode {
            crate::AntiAliasing::Off | crate::AntiAliasing::Taa => Self::Off,
            crate::AntiAliasing::Fxaa => Self::Fxaa,
            crate::AntiAliasing::Msaa4x => Self::Msaa4x,
        }
    }

    pub(crate) fn multisampled_depth(self) -> bool {
        self == Self::Msaa4x
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RasterFilter {
    Off,
    Fxaa,
    Overlay,
    TexturedOverlay,
    Msaa4x,
    OffIndexedOverlay,
    Msaa4xIndexedOverlay,
    AsciiOverlay,
    FxaaAsciiOverlay,
    Msaa4xAsciiOverlay,
}

impl RasterFilter {
    const VARIANTS: usize = Self::Msaa4xAsciiOverlay as usize + 1;

    fn for_frame(frame: Frame<'_>, aa: RasterAa, destination: FrameOutput) -> Self {
        let draws = frame.stream_draws();
        if destination.is_ascii() && draws.iter().any(|draw| draw.is_screen_overlay()) {
            return match aa {
                RasterAa::Off => Self::AsciiOverlay,
                RasterAa::Fxaa => Self::FxaaAsciiOverlay,
                RasterAa::Msaa4x => Self::Msaa4xAsciiOverlay,
            };
        }
        match aa {
            RasterAa::Off | RasterAa::Msaa4x => {
                let separate =
                    frame.visibility.is_some() && draws.iter().any(|draw| draw.is_screen_overlay());
                return match (aa, separate) {
                    (RasterAa::Off, false) => Self::Off,
                    (RasterAa::Off, true) => Self::OffIndexedOverlay,
                    (RasterAa::Msaa4x, false) => Self::Msaa4x,
                    (RasterAa::Msaa4x, true) => Self::Msaa4xIndexedOverlay,
                    (RasterAa::Fxaa, _) => unreachable!(),
                };
            }
            RasterAa::Fxaa => {}
        }
        let mut filter = Self::Fxaa;
        for &draw in draws {
            if draw.is_screen_overlay() {
                if draw.textures().next().is_some() {
                    return Self::TexturedOverlay;
                }
                filter = Self::Overlay;
            }
        }
        filter
    }

    fn overlays_before_ascii(self) -> bool {
        matches!(
            self,
            Self::Overlay
                | Self::TexturedOverlay
                | Self::OffIndexedOverlay
                | Self::Msaa4xIndexedOverlay
        )
    }

    fn overlays_after_ascii(self) -> bool {
        matches!(
            self,
            Self::AsciiOverlay | Self::FxaaAsciiOverlay | Self::Msaa4xAsciiOverlay
        )
    }

    fn fxaa(self) -> bool {
        matches!(
            self,
            Self::Fxaa | Self::Overlay | Self::TexturedOverlay | Self::FxaaAsciiOverlay
        )
    }

    fn msaa(self) -> bool {
        matches!(
            self,
            Self::Msaa4x | Self::Msaa4xIndexedOverlay | Self::Msaa4xAsciiOverlay
        )
    }
}

pub fn raster_plan(
    textured: bool,
    visibility: bool,
    destination: FrameOutput,
) -> &'static RasterPlan {
    plan(
        textured,
        visibility,
        destination,
        VertexStreams::default(),
        IndexedFrameInputs::default(),
        RasterFilter::Off,
        false,
    )
}

pub fn raster_plan_for_frame(
    frame: Frame<'_>,
    visibility: bool,
    destination: FrameOutput,
) -> &'static RasterPlan {
    plan(
        frame.is_textured(),
        visibility,
        destination,
        VertexStreams::from_frame(frame),
        IndexedFrameInputs::default(),
        RasterFilter::for_frame(frame, RasterAa::Off, destination),
        false,
    )
}

pub fn raster_plan_with_visibility(
    frame: Frame<'_>,
    destination: FrameOutput,
    indexed: IndexedFrameInputs,
    aa: RasterAa,
) -> &'static RasterPlan {
    plan(
        frame.is_textured(),
        false,
        destination,
        VertexStreams::from_frame(frame),
        indexed,
        RasterFilter::for_frame(frame, aa, destination),
        false,
    )
}

pub fn premultiplied_viewport_plan(
    frame: Frame<'_>,
    indexed: IndexedFrameInputs,
    aa: RasterAa,
) -> &'static RasterPlan {
    plan(
        frame.is_textured(),
        false,
        FrameOutput::Color,
        VertexStreams::from_frame(frame),
        indexed,
        RasterFilter::for_frame(frame, aa, FrameOutput::Color),
        true,
    )
}

type StreamedRasterPlans = [OnceLock<Box<RasterPlan>>; VertexStreams::VARIANTS];

struct RasterPlans {
    base: OnceLock<Box<RasterPlan>>,
    streamed: OnceLock<Box<StreamedRasterPlans>>,
}

impl RasterPlans {
    const fn new() -> Self {
        Self {
            base: OnceLock::new(),
            streamed: OnceLock::new(),
        }
    }
}

fn plan(
    textured: bool,
    visibility: bool,
    destination: FrameOutput,
    streams: VertexStreams,
    indexed: IndexedFrameInputs,
    filter: RasterFilter,
    premultiplied: bool,
) -> &'static RasterPlan {
    const BASE: usize = 4 * VertexStreams::VARIANTS;
    const INDEXED: usize = VisibilityInputs::VARIANTS * IndexedFrameInputs::BLEND_VARIANTS;
    const BASE_VARIANTS: usize = BASE + 2 * (INDEXED - 1);
    const VARIANTS: usize = RasterFilter::VARIANTS * BASE_VARIANTS;
    const DESTINATIONS: usize = FrameOutput::VARIANTS + 1;
    static PLANS: [[RasterPlans; VARIANTS]; DESTINATIONS] =
        [const { [const { RasterPlans::new() }; VARIANTS] }; DESTINATIONS];
    let destination_key = if premultiplied {
        FrameOutput::VARIANTS
    } else {
        destination as usize
    };
    let indexed_key = indexed.camera.index() + VisibilityInputs::VARIANTS * indexed.blend_key();
    debug_assert_eq!(indexed.shadows, Default::default());
    let key = if indexed_key == 0 {
        usize::from(textured) + usize::from(visibility) * 2 + streams.index() * 4
    } else {
        BASE + 2 * (indexed_key - 1) + usize::from(textured)
    };
    let plans = &PLANS[destination_key][key + BASE_VARIANTS * filter as usize];
    let cached = if indexed_key != 0 && streams.index() != 0 {
        &plans.streamed.get_or_init(Box::default)[streams.index()]
    } else {
        &plans.base
    };
    cached.get_or_init(|| {
        let mut graph = RenderGraph::default();
        let (color, display) = destination.graph_colors(&mut graph, "offscreen color");
        let depth_label = match (destination.is_ascii(), filter.msaa()) {
            (true, true) => "ASCII multisampled cell depth",
            (true, false) => "ASCII cell depth",
            (false, true) => "multisampled depth",
            (false, false) => "depth",
        };
        let depth = graph.transient_resource(depth_label, ResourceKind::DepthTexture);
        let straight = premultiplied.then(|| {
            graph.transient_resource("straight-alpha viewport color", ResourceKind::ColorTexture)
        });
        let scene_color = straight.unwrap_or(color);
        let fxaa_source = filter.fxaa().then(|| {
            graph.transient_resource("unfiltered scene color", ResourceKind::ColorTexture)
        });
        let inputs = streams.import(&mut graph);
        let mut writes: Vec<_> = inputs.iter().map(|&(_, id)| (id, Usage::Upload)).collect();
        let visibility_inputs = indexed.attach(&mut graph, &mut writes);
        let upload = (!writes.is_empty()).then(|| {
            let name = if indexed_key == 0 {
                "upload frame vertices"
            } else if inputs.is_empty() {
                "upload indexed visibility inputs"
            } else {
                "upload indexed visibility and frame vertices"
            };
            graph.add_pass(name, &[], &writes)
        });
        let mut reads: Vec<_> = inputs
            .iter()
            .map(|&(_, resource)| (resource, Usage::Vertex))
            .collect();
        let texture = textured.then(|| {
            graph.import_resource("texture", ResourceKind::ColorTexture, Some(Usage::Sampled))
        });
        reads.extend(texture.map(|id| (id, Usage::Sampled)));
        visibility_inputs.reads(&mut reads, true);
        if !indexed.weighted {
            visibility_inputs.blend_reads(&mut reads);
        }
        let cull = visibility_inputs.cull(&mut graph).or_else(|| {
            visibility.then(|| {
                let view = graph.import_resource(
                    "visibility camera and count",
                    ResourceKind::Buffer,
                    Some(Usage::Uniform),
                );
                let instances = graph.import_resource(
                    "instance bounds and colors",
                    ResourceKind::Buffer,
                    Some(Usage::StorageRead),
                );
                let visible =
                    graph.transient_resource("visible instance IDs", ResourceKind::Buffer);
                let indirect =
                    graph.transient_resource("indexed draw arguments", ResourceKind::Buffer);
                let cull = graph.add_pass(
                    "frustum cull",
                    &[(view, Usage::Uniform), (instances, Usage::StorageRead)],
                    &[
                        (visible, Usage::StorageWrite),
                        (indirect, Usage::StorageWrite),
                    ],
                );
                reads.extend([
                    (view, Usage::Uniform),
                    (instances, Usage::StorageRead),
                    (visible, Usage::StorageRead),
                    (indirect, Usage::Indirect),
                ]);
                cull
            })
        });
        let weighted = indexed
            .weighted
            .then(|| WeightedAttachments::new(&mut graph));
        let multisampled_color = (filter.msaa() && weighted.is_none())
            .then(|| graph.transient_resource("multisampled color", ResourceKind::ColorTexture));
        let raster_color = fxaa_source.unwrap_or(scene_color);
        let color_usage = if multisampled_color.is_some() {
            Usage::ResolveDestination
        } else {
            Usage::ColorAttachment
        };
        let opaque = weighted.map_or(raster_color, |targets| targets.opaque);
        let resolve_after_overlay =
            filter == RasterFilter::Msaa4xIndexedOverlay && multisampled_color.is_some();
        let mut writes = Vec::with_capacity(3);
        if !resolve_after_overlay {
            writes.push((opaque, color_usage));
        }
        writes.push((depth, Usage::DepthAttachment));
        writes.extend(multisampled_color.map(|source| (source, Usage::ColorAttachment)));
        let draw = graph.add_pass("draw", &reads, &writes);
        let weighted = weighted.map(|targets| {
            let mut reads: Vec<_> = texture.into_iter().map(|id| (id, Usage::Sampled)).collect();
            visibility_inputs.blend_reads(&mut reads);
            let (accumulate, resolve) = targets.add_passes(&mut graph, reads, depth, raster_color);
            (targets, accumulate, resolve)
        });
        let fxaa = fxaa_source.map(|source| {
            graph.add_pass(
                "FXAA",
                &[(source, Usage::Sampled)],
                &[(scene_color, Usage::ColorAttachment)],
            )
        });
        let overlay_reads = |textured| {
            let mut reads: Vec<_> = inputs
                .iter()
                .filter(|(stream, _)| *stream == crate::VertexStream::Vertices)
                .map(|&(_, id)| (id, Usage::Vertex))
                .collect();
            reads.extend(texture.filter(|_| textured).map(|id| (id, Usage::Sampled)));
            reads
        };
        let overlay = filter.overlays_before_ascii().then(|| {
            let mut writes = vec![(depth, Usage::DepthAttachment)];
            if resolve_after_overlay {
                writes.push((scene_color, Usage::ResolveDestination));
                writes.extend(multisampled_color.map(|source| (source, Usage::ColorAttachment)));
            } else {
                writes.push((scene_color, Usage::ColorAttachment));
            }
            graph.add_pass(
                "screen overlays",
                &overlay_reads(filter != RasterFilter::Overlay),
                &writes,
            )
        });
        let premultiply = straight.map(|source| {
            graph.add_pass(
                "premultiply viewport alpha",
                &[(source, Usage::Sampled)],
                &[(color, Usage::ColorAttachment)],
            )
        });
        let ascii = destination.add_ascii(&mut graph, color, depth, display);
        let ascii_overlay = filter.overlays_after_ascii().then(|| {
            graph.add_pass(
                "full-resolution screen overlays",
                &overlay_reads(true),
                &[(display, Usage::ColorAttachment)],
            )
        });
        let output = match destination {
            FrameOutput::Readback
            | FrameOutput::AsciiReadback
            | FrameOutput::AsciiDepthReadback => {
                let readback = graph.transient_resource("readback buffer", ResourceKind::Buffer);
                graph.add_pass(
                    "readback",
                    &[(display, Usage::TransferSource)],
                    &[(readback, Usage::TransferDestination)],
                );
                readback
            }
            FrameOutput::Surface | FrameOutput::AsciiSurface | FrameOutput::AsciiDepthSurface => {
                graph.add_pass("present", &[(display, Usage::Present)], &[]);
                display
            }
            FrameOutput::Color | FrameOutput::AsciiColor | FrameOutput::AsciiDepthColor => display,
        };
        Box::new(RasterPlan {
            graph: graph.compile(output).expect("valid built-in frame graph"),
            upload,
            streams,
            cull,
            draw,
            fxaa,
            overlay,
            premultiply,
            ascii,
            ascii_overlay,
            ascii_cells: ascii.map(|_| color),
            ascii_depth: destination.samples_ascii_depth().then_some(depth),
            fxaa_source,
            multisampled_color,
            weighted,
        })
    })
}

impl RasterPlan {
    pub fn graph(&self) -> &CompiledGraph {
        &self.graph
    }

    pub fn streams(&self) -> VertexStreams {
        self.streams
    }

    pub fn ascii_cells(&self) -> Option<ResourceId> {
        self.ascii_cells
    }

    pub fn ascii_depth(&self) -> Option<ResourceId> {
        self.ascii_depth
    }

    pub fn fxaa_source(&self) -> Option<ResourceId> {
        self.fxaa_source
    }

    pub fn multisampled_color(&self) -> Option<ResourceId> {
        self.multisampled_color
    }

    pub fn weighted_resource(&self, id: ResourceId) -> Option<WeightedResource> {
        self.weighted?
            .0
            .resources()
            .into_iter()
            .find_map(|(resource, kind)| (resource == id).then_some(kind))
    }

    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some() || self.ascii_overlay.is_some()
    }

    pub fn resolves_after_overlay(&self) -> bool {
        self.overlay.is_some() && self.multisampled_color.is_some()
    }

    pub fn steps(&self) -> impl Iterator<Item = (RasterStage, &[Transition])> {
        self.graph.passes().iter().map(|pass| {
            let stage = if Some(pass.id()) == self.upload {
                RasterStage::Upload
            } else if Some(pass.id()) == self.cull {
                RasterStage::Cull
            } else if pass.id() == self.draw {
                RasterStage::Draw
            } else if self
                .weighted
                .is_some_and(|(_, accumulate, _)| accumulate == pass.id())
            {
                RasterStage::WeightedAccumulation
            } else if self
                .weighted
                .is_some_and(|(_, _, resolve)| resolve == pass.id())
            {
                RasterStage::WeightedResolve
            } else if Some(pass.id()) == self.fxaa {
                RasterStage::Fxaa
            } else if Some(pass.id()) == self.overlay {
                RasterStage::Overlay
            } else if Some(pass.id()) == self.premultiply {
                RasterStage::Premultiply
            } else if Some(pass.id()) == self.ascii {
                RasterStage::Ascii
            } else if Some(pass.id()) == self.ascii_overlay {
                RasterStage::AsciiOverlay
            } else {
                RasterStage::Output
            };
            (stage, pass.transitions())
        })
    }
}

#[cfg(test)]
mod tests;
