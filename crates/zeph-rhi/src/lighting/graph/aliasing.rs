use zeph_render_graph::{CompiledGraph, ResourceId, Usage};

use super::LightingResource;

pub(super) fn disjoint_attachments(
    graph: &CompiledGraph,
    resources: &[(ResourceId, LightingResource)],
    earlier: (LightingResource, Usage),
    later: (LightingResource, Usage),
) -> bool {
    let lifetime = |(role, usage)| {
        let (id, _) = resources.iter().find(|(_, kind)| *kind == role)?;
        let life = graph
            .transient_lifetimes()
            .iter()
            .find(|life| life.resource == *id)?;
        graph.passes()[life.first_pass_index]
            .writes()
            .contains(&(*id, usage))
            .then_some(life)
    };
    lifetime(earlier)
        .zip(lifetime(later))
        .is_some_and(|(ao, bloom)| ao.last_pass_index < bloom.first_pass_index)
}

#[cfg(test)]
mod tests {
    use zeph_render_graph::{RenderGraph, ResourceKind};

    use super::*;

    #[test]
    fn aliasing_requires_strictly_disjoint_attachment_lifetimes() {
        for overlap in [false, true] {
            let mut graph = RenderGraph::default();
            let ao = graph.transient_resource("AO depth", ResourceKind::DepthTexture);
            let msaa = graph.transient_resource("multisampled HDR", ResourceKind::ColorTexture);
            let positions = graph.transient_resource("positions", ResourceKind::ColorTexture);
            graph.add_pass(
                "surface",
                &[],
                &[
                    (ao, Usage::DepthAttachment),
                    (positions, Usage::ColorAttachment),
                ],
            );
            let mut reads = vec![(positions, Usage::Sampled)];
            if overlap {
                reads.push((ao, Usage::DepthTest));
            }
            graph.add_pass("shade", &reads, &[(msaa, Usage::ColorAttachment)]);
            let graph = graph.compile(msaa).unwrap();
            let roles = [
                (ao, LightingResource::SurfaceDepth),
                (msaa, LightingResource::MultisampledHdr),
            ];
            let target = (LightingResource::MultisampledHdr, Usage::ColorAttachment);
            let depth = (LightingResource::SurfaceDepth, Usage::DepthAttachment);
            assert_eq!(
                disjoint_attachments(&graph, &roles, depth, target),
                !overlap
            );
            assert!(!disjoint_attachments(&graph, &roles, target, depth));
            assert!(!disjoint_attachments(
                &graph,
                &roles,
                (LightingResource::SurfaceDepth, Usage::ColorAttachment),
                target,
            ));
        }
    }
}
