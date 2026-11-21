use std::sync::OnceLock;

use zeph_render_graph::{CompiledGraph, PassId, RenderGraph, ResourceKind, Transition, Usage};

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

struct Plan {
    graph: CompiledGraph,
    cull: Option<PassId>,
    draw: PassId,
}

pub fn presentation_steps(
    textured: bool,
    visibility: bool,
) -> impl Iterator<Item = (PresentationStage, &'static [Transition])> {
    steps(textured, visibility, false).map(|(stage, transitions)| {
        let stage = match stage {
            Stage::Cull => PresentationStage::Cull,
            Stage::Draw => PresentationStage::Draw,
            Stage::Output => PresentationStage::Present,
        };
        (stage, transitions)
    })
}

pub fn offscreen_steps(
    textured: bool,
    visibility: bool,
) -> impl Iterator<Item = (OffscreenStage, &'static [Transition])> {
    steps(textured, visibility, true).map(|(stage, transitions)| {
        let stage = match stage {
            Stage::Cull => OffscreenStage::Cull,
            Stage::Draw => OffscreenStage::Draw,
            Stage::Output => OffscreenStage::Readback,
        };
        (stage, transitions)
    })
}

enum Stage {
    Cull,
    Draw,
    Output,
}

fn steps(
    textured: bool,
    visibility: bool,
    offscreen: bool,
) -> impl Iterator<Item = (Stage, &'static [Transition])> {
    assert!(!(textured && visibility));
    static PLANS: [[OnceLock<Plan>; 3]; 2] = [const { [const { OnceLock::new() }; 3] }; 2];
    let plan = PLANS[usize::from(offscreen)][usize::from(textured) + usize::from(visibility) * 2]
        .get_or_init(|| {
            let mut graph = RenderGraph::default();
            let color = if offscreen {
                graph.transient_resource("offscreen color", ResourceKind::ColorTexture)
            } else {
                graph.import_resource("surface", ResourceKind::Surface, None)
            };
            let depth = graph.transient_resource("depth", ResourceKind::DepthTexture);
            let mut reads = Vec::new();
            if textured {
                let texture = graph.import_resource(
                    "texture",
                    ResourceKind::ColorTexture,
                    Some(Usage::Sampled),
                );
                reads.push((texture, Usage::Sampled));
            }
            let cull = visibility.then(|| {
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
            });
            let draw = graph.add_pass(
                "draw",
                &reads,
                &[
                    (color, Usage::ColorAttachment),
                    (depth, Usage::DepthAttachment),
                ],
            );
            let output = if offscreen {
                let readback = graph.transient_resource("readback buffer", ResourceKind::Buffer);
                graph.add_pass(
                    "readback",
                    &[(color, Usage::TransferSource)],
                    &[(readback, Usage::TransferDestination)],
                );
                readback
            } else {
                graph.add_pass("present", &[(color, Usage::Present)], &[]);
                color
            };
            Plan {
                graph: graph.compile(output).expect("valid built-in frame graph"),
                cull,
                draw,
            }
        });
    plan.graph.passes().iter().map(|pass| {
        let stage = if Some(pass.id()) == plan.cull {
            Stage::Cull
        } else if pass.id() == plan.draw {
            Stage::Draw
        } else {
            Stage::Output
        };
        (stage, pass.transitions())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut steps = offscreen_steps(false, true);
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
                        write.resource == transition.resource && write.after == Usage::StorageWrite
                    })
            }));
        }
        assert!(matches!(steps.next(), Some((OffscreenStage::Readback, _))));
        assert!(steps.next().is_none());
    }
}
