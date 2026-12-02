use zeph_render_graph::{PassId, RenderGraph, ResourceId, ResourceKind, Usage};

use crate::{
    AlphaMode, Draw, Frame, IndexedFrameInputs, VertexStream, VertexStreams,
    visibility_inputs::VisibilityResources,
};

use super::{HdrTemporalInputs, LightingStage, LightingTemporal};

const FLAT: u8 = 1 << 0;
const SOLID_MATERIAL: u8 = 1 << 1;
const BLENDED_MATERIAL: u8 = 1 << 2;
const WORLD_LAYERS: u8 = 1 << 3;
const OVERLAY: u8 = 1 << 4;
const STREAM_VELOCITY: u8 = 1 << 5;
const WRITE_INDEXED_HISTORY: u8 = 1 << 6;
const MATERIAL_MOTION: u8 = 1 << 7;
const UNIFORMS: u16 = 1 << 8;
const MATERIAL: u8 = SOLID_MATERIAL | BLENDED_MATERIAL;

#[derive(Clone, Copy, Default)]
pub struct LightingInputs(u16);

impl LightingInputs {
    pub(super) const VARIANTS: usize = UNIFORMS as usize + 1;
    pub(super) const INDEXED_VARIANTS: usize = 4;

    pub(super) fn for_frame(frame: Frame<'_>, temporal: Option<HdrTemporalInputs>) -> Self {
        let lighting = frame.lighting.expect("HDR graph requires lighting inputs");
        let mut flags = UNIFORMS;
        if !lighting.vertices.is_empty() {
            flags |= u16::from(FLAT);
        }
        if matches!(
            temporal,
            Some(HdrTemporalInputs::Stream | HdrTemporalInputs::Mixed { .. })
        ) {
            flags |= u16::from(STREAM_VELOCITY);
            if !frame.material_details.is_empty() {
                flags |= u16::from(MATERIAL_MOTION);
            }
        }
        if matches!(
            temporal,
            Some(
                HdrTemporalInputs::Indexed {
                    upload_history: true
                } | HdrTemporalInputs::Mixed {
                    upload_history: true
                }
            )
        ) {
            flags |= u16::from(WRITE_INDEXED_HISTORY);
        }
        if frame.visibility.is_some() {
            for &draw in frame.hdr_composition_draws() {
                if draw.is_hdr_overlay() && lighting.shows_overlay() {
                    flags |= u16::from(OVERLAY);
                } else if world_layer(draw, lighting) {
                    flags |= u16::from(WORLD_LAYERS);
                }
            }
            return Self(flags);
        }
        for &draw in frame.draws {
            flags |= u16::from(if draw.lighting_material_bindings().is_some() {
                if draw.alpha == AlphaMode::Blend {
                    BLENDED_MATERIAL
                } else {
                    SOLID_MATERIAL
                }
            } else if draw.is_hdr_overlay() && lighting.shows_overlay() {
                OVERLAY
            } else if world_layer(draw, lighting) {
                WORLD_LAYERS
            } else {
                0
            });
        }
        Self(flags)
    }

    pub fn uploads_flat_vertices(self) -> bool {
        self.includes(FLAT)
    }

    pub(super) fn has_overlay(self) -> bool {
        self.includes(OVERLAY)
    }

    pub(super) fn has_world_layers(self) -> bool {
        self.includes(WORLD_LAYERS)
    }

    pub(super) fn streams_velocity(self) -> bool {
        self.includes(STREAM_VELOCITY)
    }

    pub fn vertex_streams(self) -> VertexStreams {
        let materials = self.includes(MATERIAL);
        VertexStreams::from_presence(
            materials || self.includes(WORLD_LAYERS | OVERLAY),
            materials,
            materials,
        )
    }

    pub(super) const fn index(self) -> usize {
        if self.0 == 0 {
            0
        } else {
            (self.0 - UNIFORMS) as usize + 1
        }
    }

    pub(super) fn indexed_key(self) -> usize {
        debug_assert_eq!(
            self.0
                & !u16::from(
                    WRITE_INDEXED_HISTORY | OVERLAY | WORLD_LAYERS | FLAT | STREAM_VELOCITY
                ),
            UNIFORMS
        );
        usize::from(self.includes(WRITE_INDEXED_HISTORY)) + 2 * usize::from(self.includes(OVERLAY))
    }

    pub(super) fn indexed_flat_key(self) -> usize {
        if self.streams_velocity() {
            2
        } else {
            usize::from(self.uploads_flat_vertices())
        }
    }

    const fn includes(self, flags: u8) -> bool {
        self.0 & flags as u16 != 0
    }

    pub(super) fn attach(
        self,
        graph: &mut RenderGraph,
        mode: LightingTemporal,
        indexed: IndexedFrameInputs,
        overlay_stage: LightingStage,
    ) -> (Option<PassId>, InputResources) {
        let mut buffer = |name| graph.import_resource(name, ResourceKind::Buffer, None);
        let uniforms = self.has_upload().then(|| buffer("HDR lighting uniforms"));
        let flat = self
            .uploads_flat_vertices()
            .then(|| buffer("HDR flat vertices"));
        let streams = self.vertex_streams().import(graph);
        let mut writes: Vec<_> = uniforms
            .into_iter()
            .chain(flat)
            .map(|id| (id, Usage::Upload))
            .collect();
        writes.extend(streams.iter().map(|&(_, id)| (id, Usage::Upload)));
        let temporal = TemporalResources::attach(graph, self, mode, &mut writes);
        let visibility = indexed.attach(graph, &mut writes);
        let upload =
            (!writes.is_empty()).then(|| graph.add_pass("upload HDR frame inputs", &[], &writes));
        (
            upload,
            InputResources {
                layout: self,
                uniforms,
                flat,
                streams,
                temporal,
                visibility,
                overlay_stage,
                weighted: indexed.weighted,
            },
        )
    }

    fn has_upload(self) -> bool {
        self.0 & UNIFORMS != 0
    }
}

fn world_layer(draw: Draw, lighting: super::LightingFrame<'_>) -> bool {
    (lighting.shows_world_guides()
        && (draw.is_hdr_world_guide() || draw.hdr_world_sprite().is_some()))
        || (lighting.shows_particles() && draw.is_particle())
}

pub(super) struct InputResources {
    layout: LightingInputs,
    uniforms: Option<ResourceId>,
    flat: Option<ResourceId>,
    streams: Vec<(VertexStream, ResourceId)>,
    temporal: TemporalResources,
    pub(super) visibility: VisibilityResources,
    overlay_stage: LightingStage,
    weighted: bool,
}

impl InputResources {
    pub(super) fn reads(
        &self,
        stage: LightingStage,
        mode: LightingTemporal,
    ) -> Vec<(ResourceId, Usage)> {
        use LightingStage::*;
        let layout = self.layout;
        let screen_overlay = stage == self.overlay_stage && layout.has_overlay();
        let (uniform, flat, materials, layer) = match stage {
            Shadow | LocalShadow | Surface => (true, true, layout.includes(SOLID_MATERIAL), false),
            Shade if mode == LightingTemporal::Off => (
                true,
                true,
                layout.includes(MATERIAL),
                layout.includes(WORLD_LAYERS),
            ),
            Shade => (true, true, layout.includes(SOLID_MATERIAL), false),
            MotionReproject if layout.streams_velocity() => {
                (true, true, layout.includes(SOLID_MATERIAL), false)
            }
            TemporalLayers => (
                true,
                false,
                layout.includes(BLENDED_MATERIAL),
                layout.includes(WORLD_LAYERS),
            ),
            ToneMap => (true, false, false, screen_overlay),
            Fxaa | AsciiOverlay if screen_overlay => (true, false, false, true),
            Bloom => (true, false, false, false),
            WeightedAccumulation => (true, false, false, false),
            _ => (false, false, false, false),
        };
        let mut reads = Vec::new();
        if uniform {
            reads.extend(self.uniforms.map(|id| (id, Usage::Uniform)));
        }
        if flat {
            reads.extend(self.flat.map(|id| (id, Usage::Vertex)));
        }
        for &(stream, id) in &self.streams {
            let used = match stream {
                VertexStream::Vertices => materials || layer,
                VertexStream::MaterialDetails => materials,
                VertexStream::MaterialUvs => materials && stage != MotionReproject,
                VertexStream::Motion => false,
            };
            if used {
                reads.push((id, Usage::Vertex));
            }
        }
        self.temporal.reads(stage, layout, &mut reads);
        if matches!(stage, Surface | Shade) {
            self.visibility.reads(&mut reads, false);
        }
        if matches!(stage, Shadow | LocalShadow) {
            self.visibility
                .shadow_reads(&mut reads, stage == LocalShadow);
        }
        if stage == WeightedAccumulation
            || (!self.weighted
                && (stage == TemporalLayers || (stage == Shade && mode == LightingTemporal::Off)))
        {
            self.visibility.blend_reads(&mut reads);
        }
        reads
    }
}

#[derive(Default)]
struct TemporalResources {
    settings: Option<ResourceId>,
    camera: Option<ResourceId>,
    flat_motion: Option<ResourceId>,
    material_motion: Option<ResourceId>,
    indexed_clip: Option<ResourceId>,
    indexed_poses: Option<ResourceId>,
}

impl TemporalResources {
    fn attach(
        graph: &mut RenderGraph,
        inputs: LightingInputs,
        mode: LightingTemporal,
        writes: &mut Vec<(ResourceId, Usage)>,
    ) -> Self {
        if !inputs.has_upload() || mode == LightingTemporal::Off {
            return Self::default();
        }
        let mut upload = |name, resident| {
            let id = graph.import_resource(name, ResourceKind::Buffer, resident);
            if resident.is_none() {
                writes.push((id, Usage::Upload));
            }
            id
        };
        let settings = Some(upload("temporal settings", None));
        if mode.indexed() {
            let resident = !inputs.includes(WRITE_INDEXED_HISTORY);
            return Self {
                settings,
                flat_motion: inputs
                    .streams_velocity()
                    .then(|| upload("HDR flat motion vertices", None)),
                indexed_clip: Some(upload(
                    "previous HDR camera",
                    resident.then_some(Usage::Uniform),
                )),
                indexed_poses: Some(upload(
                    "previous HDR instance poses",
                    resident.then_some(Usage::StorageRead),
                )),
                ..Self::default()
            };
        }
        let stream = inputs.includes(STREAM_VELOCITY);
        Self {
            settings,
            camera: (!stream).then(|| upload("HDR reprojection transform", None)),
            flat_motion: (stream && inputs.uploads_flat_vertices())
                .then(|| upload("HDR flat motion vertices", None)),
            material_motion: (stream && inputs.includes(MATERIAL_MOTION))
                .then(|| upload("HDR material motion vertices", None)),
            ..Self::default()
        }
    }

    fn reads(
        &self,
        stage: LightingStage,
        inputs: LightingInputs,
        reads: &mut Vec<(ResourceId, Usage)>,
    ) {
        if stage == LightingStage::Shade && self.indexed_clip.is_some() {
            reads.extend(self.settings.map(|id| (id, Usage::Uniform)));
            reads.extend(self.indexed_clip.map(|id| (id, Usage::Uniform)));
            reads.extend(self.indexed_poses.map(|id| (id, Usage::StorageRead)));
            reads.extend(self.flat_motion.map(|id| (id, Usage::Vertex)));
        } else if stage == LightingStage::TemporalResolve {
            reads.extend(self.settings.map(|id| (id, Usage::Uniform)));
        } else if stage == LightingStage::MotionReproject {
            reads.extend(self.settings.map(|id| (id, Usage::Uniform)));
            reads.extend(self.camera.map(|id| (id, Usage::Uniform)));
            reads.extend(self.flat_motion.map(|id| (id, Usage::Vertex)));
            if inputs.includes(SOLID_MATERIAL) {
                reads.extend(self.material_motion.map(|id| (id, Usage::Vertex)));
            }
        }
    }
}
