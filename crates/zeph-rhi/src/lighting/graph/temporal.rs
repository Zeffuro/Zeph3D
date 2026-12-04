use zeph_render_graph::{PassId, RenderGraph, ResourceId, ResourceKind, Usage};

use super::{
    HDR_TEMPORAL_COMPOSE_PASS, HDR_TEMPORAL_DEPTH_COPY_PASS, HDR_TEMPORAL_LAYERS_PASS,
    HDR_TEMPORAL_RESOLVE_PASS, LightingResource, LightingStage, LightingTemporal,
};
use crate::{AlphaMode, Draw, Frame, HdrWorldSpriteMode, lighting::inputs::InputResources};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layers {
    None,
    ReadOnly,
    CopyDepth,
}

impl Layers {
    pub(super) fn for_frame(frame: Frame<'_>) -> Self {
        let lighting = frame.lighting.unwrap();
        let world_layers = lighting.shows_world_guides();
        let composition_draws = frame.hdr_composition_draws();
        if world_layers
            && composition_draws
                .iter()
                .any(Draw::writes_hdr_composition_depth)
        {
            Self::CopyDepth
        } else if (world_layers
            && frame.visibility.is_some()
            && composition_draws
                .iter()
                .any(|draw| draw.hdr_world_sprite_mode() == Some(HdrWorldSpriteMode::Blend)))
            || frame.draws.iter().any(|draw| {
                draw.alpha == AlphaMode::Blend
                    && !draw.is_hdr_overlay()
                    && (!draw.is_particle() || lighting.shows_particles())
            })
        {
            Self::ReadOnly
        } else {
            Self::None
        }
    }
}

pub(super) struct Section<'a> {
    pub graph: &'a mut RenderGraph,
    pub passes: &'a mut Vec<(PassId, LightingStage)>,
    pub resources: &'a mut Vec<(ResourceId, LightingResource)>,
}

impl Section<'_> {
    pub fn copy_depth(&mut self, depth: ResourceId, layers: Layers) -> ResourceId {
        if layers != Layers::CopyDepth {
            return depth;
        }
        let copied = self
            .graph
            .transient_resource("HDR composition depth", ResourceKind::DepthTexture);
        self.add(
            LightingStage::TemporalDepthCopy,
            HDR_TEMPORAL_DEPTH_COPY_PASS,
            &[(depth, Usage::TransferSource)],
            &[(copied, Usage::TransferDestination)],
        );
        self.resources
            .push((copied, LightingResource::TemporalCompositionDepth));
        copied
    }

    fn add(
        &mut self,
        stage: LightingStage,
        name: &str,
        reads: &[(ResourceId, Usage)],
        writes: &[(ResourceId, Usage)],
    ) {
        self.passes
            .push((self.graph.add_pass(name, reads, writes), stage));
    }
}

pub(super) fn add_reprojection(
    section: &mut Section<'_>,
    buffers: &InputResources,
    mode: LightingTemporal,
    streamed: bool,
    (depth, previous_depth): (ResourceId, ResourceId),
) -> ResourceId {
    let vectors = section
        .graph
        .transient_resource("HDR motion and validity", ResourceKind::ColorTexture);
    section
        .resources
        .push((vectors, LightingResource::MotionVectors));
    let mut reads = buffers.reads(LightingStage::MotionReproject, mode);
    reads.push((previous_depth, Usage::Sampled));
    let label = if streamed {
        reads.push((depth, Usage::DepthTest));
        let order = section.graph.import_resource(
            "HDR motion triangle order",
            ResourceKind::Buffer,
            Some(Usage::Index),
        );
        reads.push((order, Usage::Index));
        "raster HDR motion vectors"
    } else {
        reads.push((depth, Usage::Sampled));
        "reproject HDR camera motion"
    };
    section.add(
        LightingStage::MotionReproject,
        label,
        &reads,
        &[(vectors, Usage::ColorAttachment)],
    );
    vectors
}

pub(super) struct TemporalImages {
    pub hdr: ResourceId,
    pub motion: ResourceId,
    pub opaque: ResourceId,
    pub layer_depth: ResourceId,
}

pub(super) fn add_history(
    section: &mut Section<'_>,
    buffers: &InputResources,
    mode: LightingTemporal,
    images: TemporalImages,
    layers: Layers,
    shade_inputs: &[(ResourceId, Usage)],
) {
    let previous = section.graph.import_resource(
        "previous linear HDR history",
        ResourceKind::ColorTexture,
        Some(Usage::Sampled),
    );
    let history = section.graph.import_resource(
        "current linear HDR history",
        ResourceKind::ColorTexture,
        None,
    );
    section.resources.extend([
        (previous, LightingResource::TemporalPreviousColor),
        (history, LightingResource::TemporalColor),
    ]);
    let mut reads = buffers.reads(LightingStage::TemporalResolve, mode);
    reads.extend([
        (images.hdr, Usage::Sampled),
        (images.motion, Usage::Sampled),
        (previous, Usage::Sampled),
    ]);
    section.add(
        LightingStage::TemporalResolve,
        HDR_TEMPORAL_RESOLVE_PASS,
        &reads,
        &[(history, Usage::ColorAttachment)],
    );
    section.add(
        LightingStage::TemporalCompose,
        HDR_TEMPORAL_COMPOSE_PASS,
        &[(history, Usage::Sampled)],
        &[(images.opaque, Usage::ColorAttachment)],
    );
    if layers != Layers::None {
        let mut reads = buffers.reads(LightingStage::TemporalLayers, mode);
        reads.extend_from_slice(shade_inputs);
        let mut writes = vec![(images.hdr, Usage::ColorAttachment)];
        if layers == Layers::CopyDepth {
            writes.push((images.layer_depth, Usage::DepthAttachment));
        } else {
            reads.push((images.layer_depth, Usage::DepthTest));
        }
        section.add(
            LightingStage::TemporalLayers,
            HDR_TEMPORAL_LAYERS_PASS,
            &reads,
            &writes,
        );
    }
}
