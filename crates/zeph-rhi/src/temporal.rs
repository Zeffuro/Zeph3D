use std::sync::OnceLock;

use zeph_render_graph::{CompiledGraph, PassId, RenderGraph, ResourceKind, Transition, Usage};

use crate::{
    Frame, IndexedFrameInputs, IndexedTransparency, VertexStream, VertexStreams, VisibilityInputs,
    motion_graph::add_motion_display, weighted_graph::WeightedAttachments,
};

pub const TEMPORAL_SAMPLES: u8 = 8;
const CULL_PASS: &str = "Frustum cull";
const SORTED_PASS: &str = "Temporal transparency";
const WEIGHTED_PASS: &str = "Temporal weighted transparency";
pub const TEMPORAL_PASSES: &[&str] = &["Temporal raster", "Temporal resolve", "Temporal present"];
pub const TEMPORAL_BLEND_PASSES: &[&str] = &[
    TEMPORAL_PASSES[0],
    TEMPORAL_PASSES[1],
    TEMPORAL_PASSES[2],
    SORTED_PASS,
];
pub const TEMPORAL_CULL_PASSES: &[&str] = &[
    CULL_PASS,
    TEMPORAL_PASSES[0],
    TEMPORAL_PASSES[1],
    TEMPORAL_PASSES[2],
];
const TEMPORAL_CULL_BLEND_PASSES: &[&str] = &[
    CULL_PASS,
    TEMPORAL_PASSES[0],
    TEMPORAL_PASSES[1],
    TEMPORAL_PASSES[2],
    SORTED_PASS,
];
const TEMPORAL_CULL_WEIGHTED_PASSES: &[&str] = &[
    CULL_PASS,
    TEMPORAL_PASSES[0],
    TEMPORAL_PASSES[1],
    TEMPORAL_PASSES[2],
    WEIGHTED_PASS,
];

pub fn temporal_passes(blend: Option<IndexedTransparency>, cull: bool) -> &'static [&'static str] {
    match (blend, cull) {
        (None, false) => TEMPORAL_PASSES,
        (None, true) => TEMPORAL_CULL_PASSES,
        (Some(IndexedTransparency::Sorted), false) => TEMPORAL_BLEND_PASSES,
        (Some(IndexedTransparency::Sorted), true) => TEMPORAL_CULL_BLEND_PASSES,
        (Some(IndexedTransparency::Weighted), false) => &TEMPORAL_CULL_WEIGHTED_PASSES[1..],
        (Some(IndexedTransparency::Weighted), true) => TEMPORAL_CULL_WEIGHTED_PASSES,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemporalStage {
    Upload,
    Cull,
    Raster,
    Resolve,
    Present,
    Blend,
    WeightedAccumulation,
    WeightedResolve,
    MotionDisplay,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TemporalIndexedHistory {
    None,
    Camera,
    ResidentPoses,
    UploadPoses,
}

pub struct TemporalPlan {
    graph: CompiledGraph,
    upload: Option<PassId>,
    streams: VertexStreams,
    cull: Option<PassId>,
    raster: PassId,
    resolve: Option<PassId>,
    blend: Option<PassId>,
    weighted: Option<(PassId, PassId)>,
}

pub fn temporal_steps() -> impl Iterator<Item = (TemporalStage, &'static [Transition])> {
    temporal_steps_with_blend(false)
}

pub fn temporal_steps_with_blend(
    blend: bool,
) -> impl Iterator<Item = (TemporalStage, &'static [Transition])> {
    temporal_frame_steps(blend, false)
}

pub fn temporal_frame_steps(
    blend: bool,
    cull: bool,
) -> impl Iterator<Item = (TemporalStage, &'static [Transition])> {
    temporal_composition_steps(blend.then_some(IndexedTransparency::Sorted), cull)
}

pub fn temporal_composition_steps(
    blend: Option<IndexedTransparency>,
    cull: bool,
) -> impl Iterator<Item = (TemporalStage, &'static [Transition])> {
    temporal_plan(blend, cull).steps()
}

pub fn temporal_plan(blend: Option<IndexedTransparency>, cull: bool) -> &'static TemporalPlan {
    plan(
        TemporalOutput::Color(blend),
        cull,
        VertexStreams::default(),
        None,
        false,
        IndexedFrameInputs::default(),
    )
}

pub fn temporal_plan_for_frame(
    blend: Option<IndexedTransparency>,
    cull: bool,
    frame: Frame<'_>,
    history: TemporalIndexedHistory,
) -> &'static TemporalPlan {
    plan(
        TemporalOutput::Color(blend),
        cull,
        VertexStreams::for_temporal(frame),
        Some(history),
        blend.is_some() && frame.visibility.is_some(),
        IndexedFrameInputs::default(),
    )
}

pub fn temporal_plan_with_visibility(
    blend: Option<IndexedTransparency>,
    frame: Frame<'_>,
    history: TemporalIndexedHistory,
    indexed: IndexedFrameInputs,
) -> &'static TemporalPlan {
    plan(
        TemporalOutput::Color(blend),
        false,
        VertexStreams::for_temporal(frame),
        Some(history),
        blend.is_some() && frame.visibility.is_some(),
        indexed,
    )
}

pub fn ldr_motion_plan(
    frame: Frame<'_>,
    history: TemporalIndexedHistory,
    indexed: IndexedFrameInputs,
) -> &'static TemporalPlan {
    plan(
        TemporalOutput::Motion,
        false,
        VertexStreams::for_temporal(frame),
        Some(history),
        false,
        indexed,
    )
}

#[derive(Clone, Copy)]
enum TemporalOutput {
    Color(Option<IndexedTransparency>),
    Motion,
}

fn plan(
    output: TemporalOutput,
    cull: bool,
    streams: VertexStreams,
    history: Option<TemporalIndexedHistory>,
    indexed_blend: bool,
    indexed: IndexedFrameInputs,
) -> &'static TemporalPlan {
    const BASE: usize = 6 * VertexStreams::VARIANTS;
    const STREAM_VARIANTS: usize = 10 * BASE;
    const INDEXED: usize = VisibilityInputs::VARIANTS * 3;
    const VARIANTS: usize = STREAM_VARIANTS + 30 * (INDEXED - 1);
    static PLANS: [[OnceLock<Box<TemporalPlan>>; VARIANTS]; 2] =
        [const { [const { OnceLock::new() }; VARIANTS] }; 2];
    let mode = match output {
        TemporalOutput::Color(Some(IndexedTransparency::Sorted)) => 1,
        TemporalOutput::Color(Some(IndexedTransparency::Weighted)) => 2,
        _ => 0,
    };
    let history_key = history.map_or(0, |history| history as usize + 1);
    let history_key = history_key + 5 * usize::from(indexed_blend);
    debug_assert_eq!(indexed.shadows, Default::default());
    debug_assert!(!indexed.blend_camera_uploaded);
    let indexed_key = indexed.camera.index() + VisibilityInputs::VARIANTS * indexed.blend as usize;
    let key = if indexed_key == 0 {
        mode + 3 * usize::from(cull) + 6 * streams.index() + BASE * history_key
    } else {
        debug_assert_eq!(streams.index(), 0);
        STREAM_VARIANTS + 30 * (indexed_key - 1) + mode + 3 * history_key
    };
    PLANS[usize::from(matches!(output, TemporalOutput::Motion))][key].get_or_init(|| {
        Box::new(build(
            output,
            cull,
            streams,
            history,
            indexed_blend,
            indexed,
        ))
    })
}

impl TemporalPlan {
    pub fn graph(&self) -> &CompiledGraph {
        &self.graph
    }

    pub fn streams(&self) -> VertexStreams {
        self.streams
    }

    pub fn steps(&self) -> impl Iterator<Item = (TemporalStage, &[Transition])> {
        self.graph.passes().iter().map(|pass| {
            let stage = if Some(pass.id()) == self.upload {
                TemporalStage::Upload
            } else if Some(pass.id()) == self.cull {
                TemporalStage::Cull
            } else if pass.id() == self.raster {
                TemporalStage::Raster
            } else if Some(pass.id()) == self.resolve {
                TemporalStage::Resolve
            } else if Some(pass.id()) == self.blend {
                TemporalStage::Blend
            } else if self
                .weighted
                .is_some_and(|(accumulate, _)| accumulate == pass.id())
            {
                TemporalStage::WeightedAccumulation
            } else if self
                .weighted
                .is_some_and(|(_, resolve)| resolve == pass.id())
            {
                TemporalStage::WeightedResolve
            } else if self.resolve.is_some() {
                TemporalStage::Present
            } else {
                TemporalStage::MotionDisplay
            };
            (stage, pass.transitions())
        })
    }
}

fn build(
    destination: TemporalOutput,
    cull: bool,
    streams: VertexStreams,
    indexed_history: Option<TemporalIndexedHistory>,
    indexed_blend: bool,
    indexed: IndexedFrameInputs,
) -> TemporalPlan {
    let mut graph = RenderGraph::default();
    let color = graph.transient_resource("jittered color", ResourceKind::ColorTexture);
    let vectors = graph.transient_resource("motion and validity", ResourceKind::ColorTexture);
    let previous_depth = graph.import_resource(
        "previous jittered depth",
        ResourceKind::DepthTexture,
        Some(Usage::Sampled),
    );
    let next_depth =
        graph.import_resource("current jittered depth", ResourceKind::DepthTexture, None);
    let output = graph.import_resource("viewport color", ResourceKind::ColorTexture, None);
    let inputs = streams.import(&mut graph);
    let mut writes: Vec<_> = inputs.iter().map(|&(_, id)| (id, Usage::Upload)).collect();
    let mut buffer = |name, initial| {
        let id = graph.import_resource(name, ResourceKind::Buffer, initial);
        if initial.is_none() {
            writes.push((id, Usage::Upload));
        }
        id
    };
    let settings = indexed_history.map(|_| (buffer("temporal settings", None), Usage::Uniform));
    let camera = indexed_history
        .filter(|history| *history != TemporalIndexedHistory::None)
        .map(|_| (buffer("indexed temporal camera", None), Usage::Uniform));
    let poses = indexed_history
        .filter(|history| {
            matches!(
                history,
                TemporalIndexedHistory::ResidentPoses | TemporalIndexedHistory::UploadPoses
            )
        })
        .map(|history| {
            let resident = history == TemporalIndexedHistory::ResidentPoses;
            (
                buffer(
                    "previous indexed instance poses",
                    resident.then_some(Usage::StorageRead),
                ),
                Usage::StorageRead,
            )
        });
    let blend_camera =
        indexed_blend.then(|| (buffer("indexed transparency camera", None), Usage::Uniform));
    let visibility_inputs = indexed.attach(&mut graph, &mut writes);
    let upload =
        (!writes.is_empty()).then(|| graph.add_pass("upload temporal frame inputs", &[], &writes));
    let mut raster_reads = vec![(previous_depth, Usage::Sampled)];
    raster_reads.extend(settings);
    raster_reads.extend(camera);
    raster_reads.extend(poses);
    visibility_inputs.reads(&mut raster_reads, false);
    raster_reads.extend(
        inputs
            .iter()
            .map(|&(_, resource)| (resource, Usage::Vertex)),
    );
    let cull = visibility_inputs.cull(&mut graph).or_else(|| {
        cull.then(|| {
            let instances = graph.import_resource(
                "indexed instances",
                ResourceKind::Buffer,
                Some(Usage::StorageRead),
            );
            let visible =
                graph.transient_resource("visible instance indices", ResourceKind::Buffer);
            let indirect = graph.transient_resource("indexed draw arguments", ResourceKind::Buffer);
            raster_reads.extend([
                (instances, Usage::StorageRead),
                (visible, Usage::StorageRead),
                (indirect, Usage::Indirect),
            ]);
            graph.add_pass(
                CULL_PASS,
                &[(instances, Usage::StorageRead)],
                &[
                    (visible, Usage::StorageWrite),
                    (indirect, Usage::StorageWrite),
                ],
            )
        })
    });
    let raster = graph.add_pass(
        TEMPORAL_PASSES[0],
        &raster_reads,
        &[
            (color, Usage::ColorAttachment),
            (vectors, Usage::ColorAttachment),
            (next_depth, Usage::DepthAttachment),
        ],
    );
    let TemporalOutput::Color(blend) = destination else {
        add_motion_display(&mut graph, vectors, Some(next_depth), output);
        return TemporalPlan {
            graph: graph.compile(output).expect("valid LDR motion graph"),
            upload,
            streams,
            cull,
            raster,
            resolve: None,
            blend: None,
            weighted: None,
        };
    };
    let previous_color = graph.import_resource(
        "previous resolved color",
        ResourceKind::ColorTexture,
        Some(Usage::Sampled),
    );
    let history = graph.import_resource("next resolved color", ResourceKind::ColorTexture, None);
    let mut resolve_reads = vec![
        (color, Usage::Sampled),
        (vectors, Usage::Sampled),
        (previous_color, Usage::Sampled),
    ];
    resolve_reads.extend(settings);
    let resolve = graph.add_pass(
        TEMPORAL_PASSES[1],
        &resolve_reads,
        &[(history, Usage::ColorAttachment)],
    );
    let weighted = (blend == Some(IndexedTransparency::Weighted))
        .then(|| WeightedAttachments::new(&mut graph));
    graph.add_pass(
        TEMPORAL_PASSES[2],
        &[(history, Usage::Sampled)],
        &[(
            weighted.map_or(output, |targets| targets.opaque),
            Usage::ColorAttachment,
        )],
    );
    let mut sorted = None;
    let mut weighted_passes = None;
    if blend.is_some() {
        let mut blend_inputs: Vec<_> = inputs
            .iter()
            .filter(|(stream, _)| *stream != VertexStream::Motion)
            .map(|&(_, resource)| (resource, Usage::Vertex))
            .collect();
        blend_inputs.extend(blend_camera.or(settings));
        visibility_inputs.blend_reads(&mut blend_inputs);
        if let Some(targets) = weighted {
            weighted_passes =
                Some(targets.add_passes(&mut graph, blend_inputs, next_depth, output));
        } else {
            sorted = Some(graph.add_pass(
                SORTED_PASS,
                &blend_inputs,
                &[
                    (output, Usage::ColorAttachment),
                    (next_depth, Usage::DepthAttachment),
                ],
            ));
        }
    }
    TemporalPlan {
        graph: graph.compile(output).expect("valid temporal frame graph"),
        upload,
        streams,
        cull,
        raster,
        resolve: Some(resolve),
        blend: sorted,
        weighted: weighted_passes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporal_weighted_transparency_samples_the_resolved_opaque_attachment() {
        for cull in [false, true] {
            let steps: Vec<_> =
                temporal_composition_steps(Some(IndexedTransparency::Weighted), cull).collect();
            let [
                (resolve, _),
                (present, outputs),
                (accumulate, writes),
                (blend, inputs),
            ] = &steps[steps.len() - 4..]
            else {
                panic!("expected resolve, present and weighted transparency");
            };
            assert_eq!(steps.len(), 5 + usize::from(cull));
            assert_eq!(*resolve, TemporalStage::Resolve);
            assert_eq!(
                (*present, *accumulate, *blend),
                (
                    TemporalStage::Present,
                    TemporalStage::WeightedAccumulation,
                    TemporalStage::WeightedResolve
                )
            );
            let present = outputs
                .iter()
                .find(|transition| transition.after == Usage::ColorAttachment)
                .unwrap();
            assert!(inputs.contains(&Transition {
                resource: present.resource,
                before: Some(Usage::ColorAttachment),
                after: Usage::Sampled,
            }));
            assert!(
                writes
                    .iter()
                    .any(|transition| transition.after == Usage::DepthTest)
            );
            assert_eq!(
                inputs
                    .iter()
                    .filter(|transition| transition.after == Usage::Sampled)
                    .count(),
                3
            );
        }
        let plan = plan(
            TemporalOutput::Color(Some(IndexedTransparency::Weighted)),
            false,
            VertexStreams::default(),
            Some(TemporalIndexedHistory::Camera),
            true,
            IndexedFrameInputs {
                blend: crate::BufferUpdate::Resident,
                weighted: true,
                ..Default::default()
            },
        );
        assert_eq!(
            plan.steps().last().unwrap().0,
            TemporalStage::WeightedResolve
        );
    }

    #[test]
    fn temporal_indexed_raster_reads_culled_instances_and_indirect_arguments() {
        let [(first, cull), (second, raster), (third, _), (fourth, _)] =
            temporal_frame_steps(false, true)
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
        assert_eq!(
            [first, second, third, fourth],
            [
                TemporalStage::Cull,
                TemporalStage::Raster,
                TemporalStage::Resolve,
                TemporalStage::Present
            ],
        );
        for usage in [Usage::StorageRead, Usage::Indirect] {
            assert!(raster.iter().any(|read| {
                read.before == Some(Usage::StorageWrite)
                    && read.after == usage
                    && cull.iter().any(|write| write.resource == read.resource)
            }));
        }
    }

    #[test]
    fn temporal_resolve_reads_raster_targets_and_present_reads_history() {
        let [(first, raster), (second, resolve), (third, present)] =
            temporal_steps().collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(first, TemporalStage::Raster);
        assert_eq!(second, TemporalStage::Resolve);
        assert_eq!(third, TemporalStage::Present);
        let feeds = |writes: &[Transition], reads: &[Transition]| {
            reads
                .iter()
                .filter(|read| {
                    read.after == Usage::Sampled
                        && writes.iter().any(|write| {
                            write.resource == read.resource && Some(write.after) == read.before
                        })
                })
                .count()
        };
        assert_eq!(feeds(raster, resolve), 2);
        assert_eq!(feeds(resolve, present), 1);
        assert!(
            raster
                .iter()
                .any(|access| access.after == Usage::DepthAttachment)
        );
    }

    #[test]
    fn temporal_blending_preserves_history_and_composites_over_presentation() {
        let [
            (first, raster),
            (second, _),
            (third, present),
            (fourth, blend),
        ] = temporal_steps_with_blend(true)
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        assert_eq!(
            [first, second, third, fourth],
            [
                TemporalStage::Raster,
                TemporalStage::Resolve,
                TemporalStage::Present,
                TemporalStage::Blend
            ],
        );
        assert_eq!(blend.len(), 2);
        for (prior, usage) in [
            (raster, Usage::DepthAttachment),
            (present, Usage::ColorAttachment),
        ] {
            let resource = prior
                .iter()
                .find(|transition| transition.after == usage)
                .unwrap()
                .resource;
            assert!(blend.contains(&Transition {
                resource,
                before: Some(usage),
                after: usage
            }));
        }
    }
}
