use zeph_render_graph::{RenderGraph, ResourceId, ResourceKind};

use crate::Frame;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VertexStream {
    Vertices,
    MaterialDetails,
    MaterialUvs,
    Motion,
}

impl VertexStream {
    const ALL: [Self; 4] = [
        Self::Vertices,
        Self::MaterialDetails,
        Self::MaterialUvs,
        Self::Motion,
    ];

    const fn mask(self) -> u8 {
        1 << (self as u8)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Vertices => "frame vertices",
            Self::MaterialDetails => "frame material details",
            Self::MaterialUvs => "frame material UVs",
            Self::Motion => "frame motion vertices",
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct VertexStreams(u8);

impl VertexStreams {
    pub(crate) const VARIANTS: usize = 1 << VertexStream::ALL.len();

    pub fn from_frame(frame: Frame<'_>) -> Self {
        Self::from_presence(
            !frame.vertices.is_empty(),
            !frame.material_details.is_empty(),
            !frame.material_uvs.is_empty(),
        )
    }

    pub(crate) fn from_presence(vertices: bool, details: bool, uvs: bool) -> Self {
        let streams = [
            (VertexStream::Vertices, vertices),
            (VertexStream::MaterialDetails, details),
            (VertexStream::MaterialUvs, uvs),
        ];
        Self(
            streams
                .into_iter()
                .filter(|(_, present)| *present)
                .fold(0, |mask, (stream, _)| mask | stream.mask()),
        )
    }

    pub(crate) fn for_temporal(frame: Frame<'_>, raster: bool, composition: bool) -> Self {
        let streams = if frame.visibility.is_some() {
            Self::from_presence(
                raster || composition,
                raster && !frame.material_details.is_empty(),
                raster && !frame.material_uvs.is_empty(),
            )
        } else {
            Self::from_frame(frame)
        };
        if raster && streams.contains(VertexStream::Vertices) {
            Self(streams.0 | VertexStream::Motion.mask())
        } else {
            streams
        }
    }

    pub(crate) const fn index(self) -> usize {
        self.0 as usize
    }

    pub const fn contains(self, stream: VertexStream) -> bool {
        self.0 & stream.mask() != 0
    }

    pub fn iter(self) -> impl Iterator<Item = VertexStream> {
        VertexStream::ALL
            .into_iter()
            .filter(move |&stream| self.contains(stream))
    }

    pub(crate) fn import(self, graph: &mut RenderGraph) -> Vec<(VertexStream, ResourceId)> {
        // Each import is the active prefix for this frame, overwritten before its first draw.
        self.iter()
            .map(|stream| {
                (
                    stream,
                    graph.import_resource(stream.name(), ResourceKind::Buffer, None),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AlphaMode, BufferUpdate, Draw, DrawTexture, FrameOutput, IndexedFrameInputs,
        IndexedTransparency, MaterialDetailVertex, MaterialUvVertex, ResidentVisibilityInstances,
        TemporalIndexedHistory, TemporalStage, TextureSampler, TextureSlots, Vertex,
        VisibilityFrame, VisibilityInputs, VisibilityInstance, VisibilityMaterialVertex,
        VisibilityMesh, VisibilityView, ldr_motion_plan, raster_plan_for_frame,
        temporal_plan_for_frame, temporal_plan_with_visibility,
    };
    use zeph_render_graph::{CompiledGraph, Transition, Usage};

    #[test]
    fn streamed_raster_fetch_depends_on_the_uploads_for_its_layout() -> anyhow::Result<()> {
        let texture = TextureSlots::default().insert(());
        let draws = [Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: texture,
                metallic_roughness: texture,
                normal: texture,
                occlusion: texture,
                emissive: texture,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
            alpha: AlphaMode::Blend,
        }];
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[Vertex {
                color: [1.0; 4],
                ..Vertex::default()
            }; 3],
            material_details: &[MaterialDetailVertex::default(); 3],
            material_uvs: &[MaterialUvVertex::default(); 3],
            draws: &draws,
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        frame.validate()?;
        for output in [
            FrameOutput::Color,
            FrameOutput::Readback,
            FrameOutput::Surface,
        ] {
            let plan = raster_plan_for_frame(frame, false, output);
            let graph = plan.graph();
            assert_upload(graph, &VertexStream::ALL[..3]);
            assert!(!graph.passes()[1].reads().is_empty());
        }
        let temporal = temporal_plan_for_frame(
            Some(IndexedTransparency::Sorted),
            false,
            frame,
            crate::TemporalIndexedHistory::None,
        );
        let graph = temporal.graph();
        assert_upload(graph, &VertexStream::ALL);
        let blend = graph.passes().last().unwrap();
        assert_eq!(blend.reads().len(), 4);
        let upload = graph.passes().first().unwrap();
        let (settings, usage) = upload.writes()[4];
        assert_eq!(usage, Usage::Upload);
        assert_eq!(
            graph.resource(settings).unwrap().name(),
            "temporal settings"
        );
        for pass in [&graph.passes()[1], &graph.passes()[2], blend] {
            assert!(pass.reads().contains(&(settings, Usage::Uniform)));
        }
        assert!(!blend.reads().iter().any(|&(resource, _)| {
            graph.resource(resource).unwrap().name() == VertexStream::Motion.name()
        }));

        let empty = Frame {
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            ..frame
        };
        let graph = raster_plan_for_frame(empty, false, FrameOutput::Color).graph();
        assert_eq!(graph.passes().len(), 1);
        assert_eq!(graph.passes()[0].name(), "draw");
        Ok(())
    }

    #[test]
    fn mixed_temporal_streams_keep_decals_and_hud_out_of_history() -> anyhow::Result<()> {
        let mesh = VisibilityMesh::new_textured(
            vec![
                VisibilityMaterialVertex {
                    color: [1.0; 4],
                    normal_roughness: [0.0, 0.0, 1.0, 1.5],
                    ..Default::default()
                };
                3
            ],
            vec![0, 1, 2, 0, 1, 2],
        )?;
        let instances = ResidentVisibilityInstances::new(vec![VisibilityInstance {
            center_half_size: [0.0, 0.0, 0.5, 1.0],
            color: [1.0; 4],
        }])?;
        let view = VisibilityView::new(std::array::from_fn(|i| {
            std::array::from_fn(|j| f32::from(i == j))
        }))?;
        let indexed = VisibilityFrame::with_mesh(view, &mesh, &instances);
        let texture = TextureSlots::default().insert(());
        let opaque = Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: texture,
                metallic_roughness: texture,
                normal: texture,
                occlusion: texture,
                emissive: texture,
                samplers: Default::default(),
                separate_uvs: true,
            }),
            alpha: AlphaMode::Opaque,
        };
        let material_draws = [
            opaque,
            Draw {
                first_vertex: 3,
                alpha: AlphaMode::Blend,
                ..opaque
            },
        ];
        let draws = [
            Draw {
                first_vertex: 0,
                vertex_count: 3,
                texture: Some(DrawTexture::Sprite(texture)),
                alpha: AlphaMode::Blend,
            },
            Draw {
                first_vertex: 3,
                vertex_count: 3,
                texture: Some(DrawTexture::ScreenOverlay(None)),
                alpha: AlphaMode::Opaque,
            },
            Draw {
                first_vertex: 6,
                vertex_count: 3,
                texture: None,
                alpha: AlphaMode::Opaque,
            },
        ];
        let vertices = [Vertex {
            color: [1.0; 4],
            ..Vertex::default()
        }; 9];
        let late = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices[..6],
            draws: &material_draws,
            material_details: &[],
            material_uvs: &[],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: Some(indexed.with_stream_draws(&draws[..2])),
        };
        let world = Frame {
            vertices: &vertices,
            visibility: Some(indexed.with_stream_draws(&draws)),
            ..late
        };
        for frame in [late, world] {
            frame.validate()?;
        }
        let uploaded = IndexedFrameInputs {
            camera: VisibilityInputs::Direct {
                instances: BufferUpdate::Upload,
                camera: BufferUpdate::None,
            },
            ..Default::default()
        };
        let history = TemporalIndexedHistory::Camera;
        let motion = ldr_motion_plan(late, history, uploaded);
        assert!(motion.streams().iter().next().is_none());
        assert_eq!(motion.steps().count(), 3);
        let motion = ldr_motion_plan(world, history, uploaded);
        assert!(motion.streams().contains(VertexStream::Motion));
        assert_eq!(
            motion.steps().last().unwrap().0,
            TemporalStage::MotionDisplay
        );
        assert_eq!(motion.steps().count(), 3);

        for (frame, opaque) in [(late, false), (world, true)] {
            for mode in [
                None,
                Some(IndexedTransparency::Sorted),
                Some(IndexedTransparency::Weighted),
            ] {
                let weighted = mode == Some(IndexedTransparency::Weighted);
                let plan = temporal_plan_with_visibility(
                    mode,
                    frame,
                    history,
                    IndexedFrameInputs {
                        blend: if mode.is_some() {
                            BufferUpdate::Upload
                        } else {
                            BufferUpdate::None
                        },
                        weighted,
                        ..uploaded
                    },
                );
                let mut expected = vec![
                    TemporalStage::Upload,
                    TemporalStage::Raster,
                    TemporalStage::Resolve,
                    TemporalStage::Present,
                    TemporalStage::Blend,
                ];
                if weighted {
                    expected.extend([
                        TemporalStage::WeightedAccumulation,
                        TemporalStage::WeightedResolve,
                    ]);
                }
                expected.push(TemporalStage::Overlay);
                assert!(plan.steps().map(|(stage, _)| stage).eq(expected));
                assert!(plan.streams().contains(VertexStream::Vertices));
                assert_eq!(plan.streams().contains(VertexStream::Motion), opaque);
                let graph = plan.graph();
                let reads = |pass: usize, name: &str, usage| {
                    graph.passes()[pass]
                        .reads()
                        .iter()
                        .any(|&(resource, access)| {
                            access == usage && graph.resource(resource).unwrap().name() == name
                        })
                };
                assert_eq!(reads(1, "frame vertices", Usage::Vertex), opaque);
                assert_eq!(reads(1, "frame motion vertices", Usage::Vertex), opaque);
                assert!(reads(4, "frame vertices", Usage::Vertex));
                assert!(reads(4, "temporal settings", Usage::Uniform));
                assert!(reads(4, "current jittered depth", Usage::DepthTest));
                assert_eq!(
                    reads(4, "indexed transparency camera", Usage::Uniform),
                    mode == Some(IndexedTransparency::Sorted)
                );
                if weighted {
                    assert!(reads(5, "indexed transparency camera", Usage::Uniform));
                    assert!(!reads(5, "frame vertices", Usage::Vertex));
                    assert_eq!(graph.passes()[4].writes(), graph.passes()[3].writes());
                }
                assert_eq!(graph.passes().last().unwrap().reads().len(), 1);
                assert!(reads(
                    graph.passes().len() - 1,
                    "frame vertices",
                    Usage::Vertex
                ));
                let [.., color, hud] = graph.passes() else {
                    unreachable!("mixed color plan includes world color and HUD");
                };
                let [target, (hud_depth, Usage::DepthAttachment)] = hud.writes() else {
                    panic!("expected output color and isolated HUD depth");
                };
                assert_eq!(color.writes(), &[*target]);
                assert_eq!(
                    graph.resource(*hud_depth).unwrap().name(),
                    "temporal screen overlay depth"
                );
                let hud_index = graph.passes().len() - 1;
                assert!(graph.transient_lifetimes().iter().any(|lifetime| {
                    lifetime.resource == *hud_depth
                        && lifetime.first_pass_index == hud_index
                        && lifetime.last_pass_index == hud_index
                }));
            }
        }
        Ok(())
    }

    fn assert_upload(graph: &CompiledGraph, streams: &[VertexStream]) {
        let upload = &graph.passes()[0];
        let fetch = &graph.passes()[1];
        assert!(matches!(
            upload.name(),
            "upload frame vertices" | "upload temporal frame inputs"
        ));
        assert_eq!(
            upload.writes().len(),
            streams.len() + usize::from(upload.name() == "upload temporal frame inputs")
        );
        for (&(resource, usage), &stream) in upload.writes().iter().zip(streams) {
            assert_eq!(usage, Usage::Upload);
            assert_eq!(graph.resource(resource).unwrap().name(), stream.name());
            assert!(fetch.reads().contains(&(resource, Usage::Vertex)));
            assert!(fetch.transitions().contains(&Transition {
                resource,
                before: Some(Usage::Upload),
                after: Usage::Vertex
            }));
        }
    }
}
