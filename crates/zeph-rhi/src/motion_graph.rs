use std::sync::OnceLock;

use zeph_render_graph::{CompiledGraph, PassId, RenderGraph, ResourceId, ResourceKind, Usage};

pub const MOTION_DISPLAY_PASS: &str = "display motion vectors";

#[derive(Clone, Copy)]
pub enum ClipMotionStage {
    Upload,
    Raster,
    Display,
}

pub struct ClipMotionPlan {
    graph: CompiledGraph,
    upload: Option<PassId>,
    raster: PassId,
}

impl ClipMotionPlan {
    pub fn graph(&self) -> &CompiledGraph {
        &self.graph
    }

    pub fn steps(&self) -> impl Iterator<Item = ClipMotionStage> {
        self.graph.passes().iter().map(|pass| {
            if Some(pass.id()) == self.upload {
                ClipMotionStage::Upload
            } else if pass.id() == self.raster {
                ClipMotionStage::Raster
            } else {
                ClipMotionStage::Display
            }
        })
    }
}

pub(crate) fn add_motion_display(
    graph: &mut RenderGraph,
    vectors: ResourceId,
    depth: Option<ResourceId>,
    output: ResourceId,
) -> PassId {
    let mut reads = vec![(vectors, Usage::Sampled)];
    reads.extend(depth.map(|depth| (depth, Usage::Sampled)));
    graph.add_pass(
        MOTION_DISPLAY_PASS,
        &reads,
        &[(output, Usage::ColorAttachment)],
    )
}

pub fn clip_motion_plan(has_geometry: bool) -> &'static ClipMotionPlan {
    static PLANS: [OnceLock<ClipMotionPlan>; 2] = [const { OnceLock::new() }; 2];
    PLANS[usize::from(has_geometry)].get_or_init(|| {
        let mut graph = RenderGraph::default();
        let vectors = graph.transient_resource("motion and validity", ResourceKind::ColorTexture);
        let depth = graph.import_resource("current motion depth", ResourceKind::DepthTexture, None);
        let output = graph.import_resource("viewport color", ResourceKind::ColorTexture, None);
        let mut reads = Vec::new();
        let upload = has_geometry.then(|| {
            let vertices = graph.import_resource("motion vertices", ResourceKind::Buffer, None);
            let validity =
                graph.import_resource("motion history validity", ResourceKind::Buffer, None);
            let previous_depth = graph.import_resource(
                "previous motion depth",
                ResourceKind::DepthTexture,
                Some(Usage::Sampled),
            );
            reads.extend([
                (vertices, Usage::Vertex),
                (validity, Usage::Uniform),
                (previous_depth, Usage::Sampled),
            ]);
            graph.add_pass(
                "upload motion inputs",
                &[],
                &[(vertices, Usage::Upload), (validity, Usage::Upload)],
            )
        });
        let raster = graph.add_pass(
            "raster motion vectors",
            &reads,
            &[
                (vectors, Usage::ColorAttachment),
                (depth, Usage::DepthAttachment),
            ],
        );
        add_motion_display(&mut graph, vectors, None, output);
        ClipMotionPlan {
            graph: graph.compile(output).expect("valid clip motion graph"),
            upload,
            raster,
        }
    })
}
