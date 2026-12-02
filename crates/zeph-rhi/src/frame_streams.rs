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

    pub(crate) fn for_temporal(frame: Frame<'_>) -> Self {
        let streams = Self::from_frame(frame);
        if streams.contains(VertexStream::Vertices) {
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
        AlphaMode, Draw, DrawTexture, FrameOutput, IndexedTransparency, MaterialDetailVertex,
        MaterialUvVertex, TextureSampler, TextureSlots, Vertex, raster_plan_for_frame,
        temporal_plan_for_frame,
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
