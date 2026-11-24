use std::sync::OnceLock;

use zeph_render_graph::{CompiledGraph, PassId, RenderGraph, ResourceKind, Transition, Usage};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextureUploadStage {
    Copy,
    Sampled,
}

pub struct TextureUploadPlan {
    graph: CompiledGraph,
    copy: PassId,
    sampled: PassId,
}

pub fn texture_upload_plan() -> &'static TextureUploadPlan {
    static PLAN: OnceLock<TextureUploadPlan> = OnceLock::new();
    PLAN.get_or_init(|| {
        let mut graph = RenderGraph::default();
        let staging = graph.import_resource(
            "texture upload staging",
            ResourceKind::Buffer,
            Some(Usage::TransferSource),
        );
        let texture = graph.import_resource("uploaded texture", ResourceKind::ColorTexture, None);
        let copy = graph.add_pass(
            "copy texture mips",
            &[(staging, Usage::TransferSource)],
            &[(texture, Usage::TransferDestination)],
        );
        let sampled = graph.add_pass(
            "prepare texture sampling",
            &[(texture, Usage::Sampled)],
            &[],
        );
        TextureUploadPlan {
            graph: graph.compile(texture).expect("valid texture upload graph"),
            copy,
            sampled,
        }
    })
}

impl TextureUploadPlan {
    pub fn graph(&self) -> &CompiledGraph {
        &self.graph
    }

    pub fn steps(&self) -> impl Iterator<Item = (TextureUploadStage, &[Transition])> {
        self.graph.passes().iter().map(|pass| {
            let stage = if pass.id() == self.copy {
                TextureUploadStage::Copy
            } else {
                assert_eq!(pass.id(), self.sampled);
                TextureUploadStage::Sampled
            };
            (stage, pass.transitions())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_upload_defines_all_mips_before_the_sampling_handoff() {
        let plan = texture_upload_plan();
        let graph = plan.graph();
        let [copy, sampled] = graph.passes() else {
            panic!("expected a copy and sampling handoff");
        };
        let texture = graph.output();
        assert_eq!(graph.resource(texture).unwrap().initial_usage(), None);
        let [(staging, Usage::TransferSource)] = copy.reads() else {
            panic!("expected one initialized staging buffer");
        };
        let staging = graph.resource(*staging).unwrap();
        assert_eq!(staging.kind(), ResourceKind::Buffer);
        assert_eq!(staging.initial_usage(), Some(Usage::TransferSource));
        assert_eq!(copy.writes(), &[(texture, Usage::TransferDestination)]);
        assert_eq!(sampled.reads(), &[(texture, Usage::Sampled)]);
        assert!(sampled.writes().is_empty());
        assert!(graph.transient_lifetimes().is_empty());
        assert_eq!(
            plan.steps().collect::<Vec<_>>(),
            [
                (
                    TextureUploadStage::Copy,
                    &[Transition {
                        resource: texture,
                        before: None,
                        after: Usage::TransferDestination,
                    }][..],
                ),
                (
                    TextureUploadStage::Sampled,
                    &[Transition {
                        resource: texture,
                        before: Some(Usage::TransferDestination),
                        after: Usage::Sampled,
                    }][..],
                ),
            ]
        );
    }
}
