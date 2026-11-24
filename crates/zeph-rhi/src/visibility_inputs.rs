use zeph_render_graph::{PassId, RenderGraph, ResourceId, ResourceKind, Usage};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BufferUpdate {
    #[default]
    None,
    Resident,
    Upload,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexedFrameInputs {
    pub camera: VisibilityInputs,
    pub blend: BufferUpdate,
    pub blend_camera_uploaded: bool,
    pub weighted: bool,
    pub ray_shadows: bool,
    pub shadows: IndexedShadowInputs,
}

impl IndexedFrameInputs {
    pub(crate) const BLEND_VARIANTS: usize = 12;

    pub(crate) fn blend_key(self) -> usize {
        self.blend as usize
            + 3 * usize::from(self.weighted)
            + 6 * usize::from(self.blend_camera_uploaded)
    }

    pub(crate) fn attach(
        self,
        graph: &mut RenderGraph,
        writes: &mut Vec<(ResourceId, Usage)>,
    ) -> VisibilityResources {
        let mut resources = self.camera.attach(graph, writes);
        resources.blend = import_buffer(
            graph,
            writes,
            "indexed translucent instances",
            self.blend,
            Usage::Vertex,
        );
        if self.blend_camera_uploaded {
            resources.blend_camera = import_buffer(
                graph,
                writes,
                "indexed transparency camera",
                BufferUpdate::Upload,
                Usage::Uniform,
            );
        }
        resources.shadows = self.shadows.attach(graph, writes, resources.instances);
        resources
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FullShadowBuffer {
    #[default]
    None,
    Candidates,
    Resident,
    Upload,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexedShadowInputs {
    sun: u8,
    local: u8,
    pub(crate) reuse_local_atlas: bool,
    pub full: FullShadowBuffer,
}

impl IndexedShadowInputs {
    const RESIDENT: u8 = 1;
    const UPLOADED: u8 = 2;
    const FULL: u8 = 4;
    pub(crate) const VARIANTS: usize = 256;

    pub fn record_compact(&mut self, tile: usize, uploaded: bool) {
        *self.group(tile) |= if uploaded {
            Self::UPLOADED
        } else {
            Self::RESIDENT
        };
    }

    pub fn record_full(&mut self, tile: usize) {
        *self.group(tile) |= Self::FULL;
    }

    pub fn uses_full(self) -> bool {
        (self.sun | self.local) & Self::FULL != 0
    }

    pub fn reuse_local_atlas(&mut self) {
        self.reuse_local_atlas = true;
        self.local = 0;
        if !self.uses_full() {
            self.full = FullShadowBuffer::None;
        }
    }

    fn group(&mut self, tile: usize) -> &mut u8 {
        if tile < 2 {
            &mut self.sun
        } else {
            &mut self.local
        }
    }

    pub(crate) fn key(self) -> usize {
        self.sun as usize + 8 * self.local as usize + 64 * self.full as usize
    }

    fn attach(
        self,
        graph: &mut RenderGraph,
        writes: &mut Vec<(ResourceId, Usage)>,
        candidates: Option<(ResourceId, Usage)>,
    ) -> ShadowResources {
        let full = match self.full {
            FullShadowBuffer::None => None,
            FullShadowBuffer::Candidates => candidates.map(|(id, _)| id),
            FullShadowBuffer::Resident | FullShadowBuffer::Upload => import_buffer(
                graph,
                writes,
                "full indexed shadow casters",
                if self.full == FullShadowBuffer::Upload {
                    BufferUpdate::Upload
                } else {
                    BufferUpdate::Resident
                },
                Usage::Vertex,
            ),
        };
        let mut compact = |flags, resident_name, upload_name| {
            [
                (flags & Self::FULL != 0).then_some(full).flatten(),
                (flags & Self::RESIDENT != 0)
                    .then(|| {
                        import_buffer(
                            graph,
                            writes,
                            resident_name,
                            BufferUpdate::Resident,
                            Usage::Vertex,
                        )
                    })
                    .flatten(),
                (flags & Self::UPLOADED != 0)
                    .then(|| {
                        import_buffer(
                            graph,
                            writes,
                            upload_name,
                            BufferUpdate::Upload,
                            Usage::Vertex,
                        )
                    })
                    .flatten(),
            ]
        };
        ShadowResources {
            sun: compact(
                self.sun,
                "resident compacted sun casters",
                "updated compacted sun casters",
            ),
            local: compact(
                self.local,
                "resident compacted local casters",
                "updated compacted local casters",
            ),
        }
    }
}

#[derive(Default)]
struct ShadowResources {
    sun: [Option<ResourceId>; 3],
    local: [Option<ResourceId>; 3],
}

fn import_buffer(
    graph: &mut RenderGraph,
    writes: &mut Vec<(ResourceId, Usage)>,
    name: &str,
    update: BufferUpdate,
    usage: Usage,
) -> Option<ResourceId> {
    match update {
        BufferUpdate::None => None,
        BufferUpdate::Resident => {
            Some(graph.import_resource(name, ResourceKind::Buffer, Some(usage)))
        }
        BufferUpdate::Upload => {
            let id = graph.import_resource(name, ResourceKind::Buffer, None);
            writes.push((id, Usage::Upload));
            Some(id)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VisibilityInputs {
    #[default]
    None,
    Direct {
        instances: BufferUpdate,
        camera: BufferUpdate,
    },
    Indirect {
        instances: BufferUpdate,
        index_count_uploaded: bool,
        ranges: BufferUpdate,
    },
    TranslatedIndirect {
        source: BufferUpdate,
        index_count_uploaded: bool,
        ranges: BufferUpdate,
    },
}

impl VisibilityInputs {
    pub(crate) const VARIANTS: usize = 46;

    pub(crate) fn index(self) -> usize {
        match self {
            Self::None => 0,
            Self::Direct { instances, camera } => 1 + instances as usize * 3 + camera as usize,
            Self::Indirect {
                instances,
                index_count_uploaded,
                ranges,
            }
            | Self::TranslatedIndirect {
                source: instances,
                index_count_uploaded,
                ranges,
            } => {
                let offset = if matches!(self, Self::TranslatedIndirect { .. }) {
                    28
                } else {
                    10
                };
                offset
                    + instances as usize * 6
                    + usize::from(index_count_uploaded) * 3
                    + ranges as usize
            }
        }
    }

    pub(crate) fn attach(
        self,
        graph: &mut RenderGraph,
        writes: &mut Vec<(ResourceId, Usage)>,
    ) -> VisibilityResources {
        let mut buffer =
            |name: &str, update, usage| import_buffer(graph, writes, name, update, usage);
        match self {
            Self::None => VisibilityResources::default(),
            Self::Direct { instances, camera } => VisibilityResources {
                instances: buffer("compacted camera instances", instances, Usage::Vertex)
                    .map(|id| (id, Usage::Vertex)),
                view: buffer("indexed camera", camera, Usage::Uniform),
                ..VisibilityResources::default()
            },
            Self::Indirect {
                instances,
                index_count_uploaded,
                ranges,
            }
            | Self::TranslatedIndirect {
                source: instances,
                index_count_uploaded,
                ranges,
            } => {
                let view = buffer("visibility frustum", BufferUpdate::Upload, Usage::Uniform);
                let count = buffer(
                    "visibility candidate count",
                    BufferUpdate::Upload,
                    Usage::Uniform,
                );
                let translated = matches!(self, Self::TranslatedIndirect { .. });
                let translation = if translated {
                    [
                        buffer("base visibility instances", instances, Usage::StorageRead)
                            .map(|id| (id, Usage::StorageRead)),
                        buffer(
                            "visibility translation signs",
                            instances,
                            Usage::StorageRead,
                        )
                        .map(|id| (id, Usage::StorageRead)),
                        buffer(
                            "visibility translation command",
                            BufferUpdate::Upload,
                            Usage::Uniform,
                        )
                        .map(|id| (id, Usage::Uniform)),
                    ]
                } else {
                    [None; 3]
                };
                let source = if translated {
                    None
                } else {
                    buffer("candidate instances", instances, Usage::StorageRead)
                };
                // The shader owns the instance count word, while the host owns the static draw fields.
                let template = buffer(
                    "indexed draw template",
                    if index_count_uploaded {
                        BufferUpdate::Upload
                    } else {
                        BufferUpdate::Resident
                    },
                    Usage::Indirect,
                );
                let ranges = buffer("indexed material draw templates", ranges, Usage::Indirect);
                let instances = if translated {
                    Some(graph.transient_resource("candidate instances", ResourceKind::Buffer))
                } else {
                    source
                }
                .map(|id| (id, Usage::StorageRead));
                let visible = instances.is_some().then(|| {
                    graph.transient_resource("visible instance IDs", ResourceKind::Buffer)
                });
                let indirect_count =
                    graph.transient_resource("indirect instance counts", ResourceKind::Buffer);
                VisibilityResources {
                    view,
                    count,
                    instances,
                    template,
                    ranges,
                    visible,
                    translation,
                    indirect_count: Some(indirect_count),
                    ..VisibilityResources::default()
                }
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct VisibilityResources {
    view: Option<ResourceId>,
    count: Option<ResourceId>,
    instances: Option<(ResourceId, Usage)>,
    template: Option<ResourceId>,
    ranges: Option<ResourceId>,
    visible: Option<ResourceId>,
    translation: [Option<(ResourceId, Usage)>; 3],
    indirect_count: Option<ResourceId>,
    blend: Option<ResourceId>,
    blend_camera: Option<ResourceId>,
    shadows: ShadowResources,
}

impl VisibilityResources {
    pub(crate) fn blend_reads(&self, reads: &mut Vec<(ResourceId, Usage)>) {
        reads.extend(self.blend.map(|id| (id, Usage::Vertex)));
        reads.extend(self.blend_camera.map(|id| (id, Usage::Uniform)));
    }

    pub(crate) fn shadow_reads(&self, reads: &mut Vec<(ResourceId, Usage)>, local: bool) {
        let group = if local {
            &self.shadows.local
        } else {
            &self.shadows.sun
        };
        reads.extend(group.iter().flatten().map(|&id| (id, Usage::Vertex)));
    }
    pub(crate) fn cull(&self, graph: &mut RenderGraph) -> Option<PassId> {
        let count = self.indirect_count?;
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        if let Some((instances, usage)) = self.instances {
            inputs.extend(self.view.map(|id| (id, Usage::Uniform)));
            inputs.extend(self.count.map(|id| (id, Usage::Uniform)));
            if self.translation.iter().any(Option::is_some) {
                inputs.extend(self.translation.iter().flatten().copied());
                outputs.push((instances, Usage::StorageWrite));
            } else {
                inputs.push((instances, usage));
            }
        }
        let usage = if self.visible.is_some() || self.ranges.is_some() {
            Usage::StorageWrite
        } else {
            Usage::TransferDestination
        };
        outputs.push((count, usage));
        outputs.extend(self.visible.map(|id| (id, Usage::StorageWrite)));
        Some(graph.add_pass("frustum cull", &inputs, &outputs))
    }

    pub(crate) fn reads(&self, reads: &mut Vec<(ResourceId, Usage)>, uses_view: bool) {
        if uses_view && (self.instances.is_some() || self.indirect_count.is_some()) {
            reads.extend(self.view.map(|id| (id, Usage::Uniform)));
        }
        reads.extend(self.instances);
        reads.extend(self.visible.map(|id| (id, Usage::StorageRead)));
        reads.extend(
            self.ranges
                .or(self.template)
                .map(|id| (id, Usage::Indirect)),
        );
        reads.extend(self.indirect_count.map(|id| (id, Usage::Indirect)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frustum_pass_resolves_translated_candidates_before_draw_and_shadows() {
        for source in [BufferUpdate::Upload, BufferUpdate::Resident] {
            let mut shadows = IndexedShadowInputs::default();
            shadows.record_full(0);
            shadows.full = FullShadowBuffer::Candidates;
            let inputs = IndexedFrameInputs {
                camera: VisibilityInputs::TranslatedIndirect {
                    source,
                    index_count_uploaded: false,
                    ranges: BufferUpdate::Resident,
                },
                shadows,
                ..Default::default()
            };
            let mut graph = RenderGraph::default();
            let mut uploads = Vec::new();
            let resources = inputs.attach(&mut graph, &mut uploads);
            graph.add_pass("upload", &[], &uploads);
            resources.cull(&mut graph).unwrap();
            let depth = graph.import_resource("depth", ResourceKind::DepthTexture, None);
            let mut reads = Vec::new();
            resources.shadow_reads(&mut reads, false);
            graph.add_pass("shadow", &reads, &[(depth, Usage::DepthAttachment)]);
            let color = graph.import_resource("color", ResourceKind::ColorTexture, None);
            let mut reads = vec![(depth, Usage::Sampled)];
            resources.reads(&mut reads, true);
            graph.add_pass("draw", &reads, &[(color, Usage::ColorAttachment)]);
            let plan = graph.compile(color).unwrap();
            let [upload, cull, shadow, draw] = plan.passes() else {
                panic!("expected uploads and translated candidates before their consumers");
            };
            let candidates = resources.instances.unwrap().0;
            assert!(!upload.writes().contains(&(candidates, Usage::Upload)));
            assert!(cull.writes().contains(&(candidates, Usage::StorageWrite)));
            assert!(shadow.reads().contains(&(candidates, Usage::Vertex)));
            assert!(draw.reads().contains(&(candidates, Usage::StorageRead)));
            for (name, written) in [
                ("base visibility instances", source == BufferUpdate::Upload),
                (
                    "visibility translation signs",
                    source == BufferUpdate::Upload,
                ),
                ("visibility translation command", true),
            ] {
                let &(id, _) = cull
                    .reads()
                    .iter()
                    .find(|&&(id, _)| plan.resource(id).unwrap().name() == name)
                    .unwrap();
                assert_eq!(upload.writes().contains(&(id, Usage::Upload)), written);
            }
        }
    }

    #[test]
    fn shadow_groups_share_candidates_and_keep_unchanged_tiles_resident() {
        let mut shadows = IndexedShadowInputs::default();
        shadows.record_full(0);
        shadows.record_full(2);
        shadows.record_compact(1, false);
        shadows.record_compact(4, true);
        shadows.full = FullShadowBuffer::Candidates;
        let inputs = IndexedFrameInputs {
            camera: VisibilityInputs::Indirect {
                instances: BufferUpdate::Upload,
                index_count_uploaded: false,
                ranges: BufferUpdate::None,
            },
            blend: BufferUpdate::Resident,
            shadows,
            ..Default::default()
        };
        let mut graph = RenderGraph::default();
        let mut uploads = Vec::new();
        let resources = inputs.attach(&mut graph, &mut uploads);
        graph.add_pass("upload", &[], &uploads);
        resources.cull(&mut graph).unwrap();
        let output = graph.import_resource("depth", ResourceKind::DepthTexture, None);
        for (name, local) in [("sun", false), ("local", true)] {
            let mut reads = Vec::new();
            resources.shadow_reads(&mut reads, local);
            graph.add_pass(name, &reads, &[(output, Usage::DepthAttachment)]);
        }
        let plan = graph.compile(output).unwrap();
        let [upload, cull, sun, local] = plan.passes() else {
            panic!("expected the two shadow passes after visibility");
        };
        let candidates = resources.instances.unwrap().0;
        assert!(cull.reads().contains(&(candidates, Usage::StorageRead)));
        assert!(sun.reads().contains(&(candidates, Usage::Vertex)));
        assert!(local.reads().contains(&(candidates, Usage::Vertex)));
        for (pass, name, written) in [
            (sun, "resident compacted sun casters", false),
            (local, "updated compacted local casters", true),
        ] {
            let &(id, _) = pass
                .reads()
                .iter()
                .find(|&&(id, _)| id != candidates)
                .unwrap();
            assert_eq!(plan.resource(id).unwrap().name(), name);
            assert_eq!(upload.writes().contains(&(id, Usage::Upload)), written);
        }
    }

    #[test]
    fn empty_indirect_batch_clears_the_count_without_reading_candidates() {
        let mut graph = RenderGraph::default();
        let mut writes = Vec::new();
        let inputs = VisibilityInputs::Indirect {
            instances: BufferUpdate::None,
            index_count_uploaded: false,
            ranges: BufferUpdate::None,
        }
        .attach(&mut graph, &mut writes);
        graph.add_pass("upload", &[], &writes);
        inputs.cull(&mut graph).unwrap();
        let color = graph.import_resource("color", ResourceKind::ColorTexture, None);
        let mut reads = Vec::new();
        inputs.reads(&mut reads, true);
        graph.add_pass("draw", &reads, &[(color, Usage::ColorAttachment)]);
        let compiled = graph.compile(color).unwrap();
        let [_, clear, draw] = compiled.passes() else {
            panic!("expected upload, count reset, and draw");
        };
        assert!(clear.reads().is_empty());
        let [(id, Usage::TransferDestination)] = clear.writes() else {
            panic!("empty cull must only clear the instance count");
        };
        assert!(draw.reads().contains(&(*id, Usage::Indirect)));
    }
}
