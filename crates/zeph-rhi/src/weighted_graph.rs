use zeph_render_graph::{PassId, RenderGraph, ResourceId, ResourceKind, Usage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeightedResource {
    Opaque,
    Accumulation,
    OpticalDepth,
}

#[derive(Clone, Copy)]
pub(crate) struct WeightedAttachments {
    pub opaque: ResourceId,
    accumulation: ResourceId,
    optical_depth: ResourceId,
}

impl WeightedAttachments {
    pub fn new(graph: &mut RenderGraph) -> Self {
        let mut color = |name| graph.transient_resource(name, ResourceKind::ColorTexture);
        Self {
            opaque: color("opaque color for weighted transparency"),
            accumulation: color("weighted color accumulation"),
            optical_depth: color("weighted optical depth"),
        }
    }

    pub fn resources(self) -> [(ResourceId, WeightedResource); 3] {
        [
            (self.opaque, WeightedResource::Opaque),
            (self.accumulation, WeightedResource::Accumulation),
            (self.optical_depth, WeightedResource::OpticalDepth),
        ]
    }

    pub fn add_passes(
        self,
        graph: &mut RenderGraph,
        mut reads: Vec<(ResourceId, Usage)>,
        depth: ResourceId,
        output: ResourceId,
    ) -> (PassId, PassId) {
        reads.push((depth, Usage::DepthTest));
        let accumulate = graph.add_pass(
            "weighted transparency accumulation",
            &reads,
            &[
                (self.accumulation, Usage::ColorAttachment),
                (self.optical_depth, Usage::ColorAttachment),
            ],
        );
        let resolve = graph.add_pass(
            "weighted transparency resolve",
            &[
                (self.opaque, Usage::Sampled),
                (self.accumulation, Usage::Sampled),
                (self.optical_depth, Usage::Sampled),
            ],
            &[(output, Usage::ColorAttachment)],
        );
        (accumulate, resolve)
    }
}
