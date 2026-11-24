use std::sync::OnceLock;

use zeph_render_graph::{
    CompiledGraph, PassId, RenderGraph, ResourceId, ResourceKind, Transition, Usage,
};

use crate::{
    Frame, IndexedFrameInputs, VertexStreams, VisibilityInputs, WeightedResource, ascii,
    weighted_graph::WeightedAttachments,
};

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
                    ascii::Source::Color => Self::AsciiSurface,
                    ascii::Source::Depth => Self::AsciiDepthSurface,
                }
            }
            (Self::Color | Self::AsciiColor | Self::AsciiDepthColor, source) => match source {
                ascii::Source::Color => Self::AsciiColor,
                ascii::Source::Depth => Self::AsciiDepthColor,
            },
            (Self::Readback | Self::AsciiReadback | Self::AsciiDepthReadback, source) => {
                match source {
                    ascii::Source::Color => Self::AsciiReadback,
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
}

impl RasterFilter {
    fn for_frame(frame: Frame<'_>, aa: RasterAa) -> Self {
        match aa {
            RasterAa::Off => return Self::Off,
            RasterAa::Msaa4x => return Self::Msaa4x,
            RasterAa::Fxaa => {}
        }
        let mut filter = Self::Fxaa;
        for &draw in frame.draws {
            if draw.is_screen_overlay() {
                if draw.textures().next().is_some() {
                    return Self::TexturedOverlay;
                }
                filter = Self::Overlay;
            }
        }
        filter
    }

    fn has_overlay(self) -> bool {
        matches!(self, Self::Overlay | Self::TexturedOverlay)
    }

    fn fxaa(self) -> bool {
        matches!(self, Self::Fxaa | Self::Overlay | Self::TexturedOverlay)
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
        RasterFilter::Off,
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
        RasterFilter::for_frame(frame, aa),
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
        RasterFilter::for_frame(frame, aa),
        true,
    )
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
    const VARIANTS: usize = 5 * BASE_VARIANTS;
    const DESTINATIONS: usize = FrameOutput::VARIANTS + 1;
    static PLANS: [[OnceLock<Box<RasterPlan>>; VARIANTS]; DESTINATIONS] =
        [const { [const { OnceLock::new() }; VARIANTS] }; DESTINATIONS];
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
        debug_assert_eq!(streams.index(), 0);
        BASE + 2 * (indexed_key - 1) + usize::from(textured)
    };
    PLANS[destination_key][key + BASE_VARIANTS * filter as usize].get_or_init(|| {
        let mut graph = RenderGraph::default();
        let (color, display) = destination.graph_colors(&mut graph, "offscreen color");
        let depth_label = match (destination.is_ascii(), filter == RasterFilter::Msaa4x) {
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
            } else {
                "upload indexed visibility inputs"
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
        let multisampled_color = (filter == RasterFilter::Msaa4x && weighted.is_none())
            .then(|| graph.transient_resource("multisampled color", ResourceKind::ColorTexture));
        let raster_color = fxaa_source.unwrap_or(scene_color);
        let color_usage = if multisampled_color.is_some() {
            Usage::ResolveDestination
        } else {
            Usage::ColorAttachment
        };
        let opaque = weighted.map_or(raster_color, |targets| targets.opaque);
        let mut writes = vec![(opaque, color_usage), (depth, Usage::DepthAttachment)];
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
        let overlay = filter.has_overlay().then(|| {
            let mut reads = Vec::new();
            reads.extend(
                inputs
                    .iter()
                    .filter(|(stream, _)| *stream == crate::VertexStream::Vertices)
                    .map(|&(_, id)| (id, Usage::Vertex)),
            );
            if filter == RasterFilter::TexturedOverlay {
                reads.extend(texture.map(|id| (id, Usage::Sampled)));
            }
            graph.add_pass(
                "screen overlays",
                &reads,
                &[
                    (scene_color, Usage::ColorAttachment),
                    (depth, Usage::DepthAttachment),
                ],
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
        self.overlay.is_some()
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
            } else {
                RasterStage::Output
            };
            (stage, pass.transitions())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_surface_resolves_cells_into_the_presented_image() {
        let destination = FrameOutput::AsciiSurface;
        let raster = raster_plan(false, false, destination);
        let lighting =
            crate::lighting_plan(destination, true, true, false, crate::LightingTemporal::Off);
        for graph in [raster.graph(), lighting.graph()] {
            let [.., scene, glyphs, present] = graph.passes() else {
                panic!("expected scene rendering, glyph resolve and present");
            };
            assert_eq!(glyphs.name(), "ASCII glyph resolve");
            let &[(cells, Usage::Sampled), (rows, Usage::Uniform)] = glyphs.reads() else {
                panic!("expected cell color and glyph rows");
            };
            assert_eq!(graph.resource(cells).unwrap().name(), "ASCII cell color");
            assert_eq!(
                graph.resource(rows).unwrap().initial_usage(),
                Some(Usage::Uniform)
            );
            assert!(scene.writes().contains(&(cells, Usage::ColorAttachment)));
            assert_ne!(cells, graph.output());
            assert_eq!(glyphs.writes(), &[(graph.output(), Usage::ColorAttachment)]);
            assert_eq!(present.reads(), &[(graph.output(), Usage::Present)]);
        }
    }

    #[test]
    fn ascii_depth_readback_samples_camera_depth_and_copies_the_glyph_image() {
        let destination = FrameOutput::Readback.ascii(ascii::Source::Depth);
        let raster = raster_plan(false, false, destination);
        let lighting =
            crate::lighting_plan(destination, true, true, false, crate::LightingTemporal::Off);
        for graph in [raster.graph(), lighting.graph()] {
            let [.., glyphs, readback] = graph.passes() else {
                panic!("expected glyph resolve and readback");
            };
            assert_eq!(glyphs.name(), "ASCII glyph resolve");
            let &(depth, Usage::Sampled) = glyphs.reads().last().unwrap() else {
                panic!("expected a sampled depth input");
            };
            assert_eq!(graph.resource(depth).unwrap().name(), "ASCII cell depth");
            assert!(glyphs.transitions().iter().any(|transition| {
                transition.resource == depth
                    && transition.before == Some(Usage::DepthAttachment)
                    && transition.after == Usage::Sampled
            }));
            let &[(display, Usage::ColorAttachment)] = glyphs.writes() else {
                panic!("expected glyph output");
            };
            assert_eq!(readback.reads(), &[(display, Usage::TransferSource)]);
        }
    }

    #[test]
    fn fxaa_delivers_the_filtered_image_to_present_and_readback() {
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: None,
            visibility: None,
        };
        for (destination, final_usage) in [
            (FrameOutput::Surface, Usage::Present),
            (FrameOutput::Readback, Usage::TransferSource),
        ] {
            let plan = raster_plan_with_visibility(
                frame,
                destination,
                IndexedFrameInputs::default(),
                RasterAa::Fxaa,
            );
            let [draw, fxaa, output] = plan.graph().passes() else {
                panic!("expected draw, FXAA and output");
            };
            let source = plan.fxaa_source().unwrap();
            assert!(draw.writes().contains(&(source, Usage::ColorAttachment)));
            assert_eq!(fxaa.reads(), &[(source, Usage::Sampled)]);
            let filtered = fxaa.writes()[0].0;
            assert_ne!(source, filtered);
            assert_eq!(output.reads(), &[(filtered, final_usage)]);
        }
    }

    #[test]
    fn premultiplied_viewport_delivers_display_color_after_raster_and_filtering() {
        let frame = Frame {
            clear: [0.1, 0.2, 0.3, 0.5],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: None,
            visibility: None,
        };
        for aa in [RasterAa::Off, RasterAa::Fxaa, RasterAa::Msaa4x] {
            let plan = premultiplied_viewport_plan(frame, IndexedFrameInputs::default(), aa);
            let graph = plan.graph();
            let [.., producer, premultiply] = graph.passes() else {
                panic!("expected straight-alpha color and premultiplication passes");
            };
            assert_eq!(
                producer.name(),
                if aa == RasterAa::Fxaa { "FXAA" } else { "draw" }
            );
            let &[(source, Usage::Sampled)] = premultiply.reads() else {
                panic!("expected one sampled straight-alpha attachment");
            };
            assert_ne!(source, graph.output());
            let write = if aa == RasterAa::Msaa4x {
                Usage::ResolveDestination
            } else {
                Usage::ColorAttachment
            };
            assert!(producer.writes().contains(&(source, write)));
            assert!(premultiply.transitions().contains(&Transition {
                resource: source,
                before: Some(write),
                after: Usage::Sampled,
            }));
            assert_eq!(
                premultiply.writes(),
                &[(graph.output(), Usage::ColorAttachment)]
            );
            assert!(matches!(
                plan.steps().last(),
                Some((RasterStage::Premultiply, _))
            ));
        }
    }

    #[test]
    fn offscreen_draw_transfers_the_color_target_into_readback() {
        let mut steps = offscreen_steps(true, false);
        let Some((OffscreenStage::Draw, draw)) = steps.next() else {
            panic!("expected a draw before readback");
        };
        let color = draw
            .iter()
            .find(|transition| transition.after == Usage::ColorAttachment)
            .unwrap();
        let Some((OffscreenStage::Readback, transfer)) = steps.next() else {
            panic!("expected readback after drawing");
        };
        assert!(transfer.contains(&Transition {
            resource: color.resource,
            before: Some(Usage::ColorAttachment),
            after: Usage::TransferSource
        }));
        assert!(
            transfer
                .iter()
                .any(|resource| resource.after == Usage::TransferDestination)
        );
        assert!(steps.next().is_none());
    }

    #[test]
    fn visibility_stages_feed_the_draw_and_readback() {
        for textured in [false, true] {
            let mut steps = offscreen_steps(textured, true);
            let Some((OffscreenStage::Cull, cull)) = steps.next() else {
                panic!("expected cull");
            };
            let Some((OffscreenStage::Draw, draw)) = steps.next() else {
                panic!("expected draw after cull");
            };
            for after in [Usage::StorageRead, Usage::Indirect] {
                assert!(draw.iter().any(|transition| {
                    transition.after == after
                        && transition.before == Some(Usage::StorageWrite)
                        && cull.iter().any(|write| {
                            write.resource == transition.resource
                                && write.after == Usage::StorageWrite
                        })
                }));
            }
            assert!(matches!(steps.next(), Some((OffscreenStage::Readback, _))));
            assert!(steps.next().is_none());
        }
    }
}
