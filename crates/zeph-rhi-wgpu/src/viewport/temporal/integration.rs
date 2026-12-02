use anyhow::{Result, ensure};
use glam::Mat4;
use zeph_rhi::{
    Draw, DrawTexture, Extent, Frame, HdrMotion, IndexedTransparency, MotionVertex, TemporalInput,
};

use crate::{
    render::RenderDevice,
    visibility::{IndexedShadeSubmission, IndexedTemporalPass},
};

use super::{
    EncodedTemporal, HdrInput, HdrReprojection, Input, Temporal, depth_copy_supported,
    materials_supported,
};

pub(crate) struct TemporalRequest<'a> {
    pub frame: Frame<'a>,
    pub vertices: &'a [MotionVertex],
    pub hdr_motion: Option<HdrMotion<'a>>,
    pub continuous: bool,
    pub visualize_motion: bool,
}

impl<'a> TemporalRequest<'a> {
    pub(crate) fn from_input(
        frame: Frame<'a>,
        input: Option<TemporalInput<'a>>,
        continuous: bool,
    ) -> Option<Self> {
        let (vertices, hdr_motion) = match input {
            Some(TemporalInput::Clip(vertices)) => (vertices, None),
            Some(TemporalInput::Hdr(motion)) => (&[][..], Some(motion)),
            None if frame.visibility.is_some() || frame.lighting.is_some() => (&[][..], None),
            None => return None,
        };
        Some(Self {
            frame,
            vertices,
            hdr_motion,
            continuous,
            visualize_motion: false,
        })
    }
}

pub(crate) struct PreparedTemporal<'a> {
    request: TemporalRequest<'a>,
    hdr_clip: Option<Mat4>,
    pub(in crate::viewport) hdr_motion: Option<HdrMotion<'a>>,
    pub(in crate::viewport) reprojection: HdrReprojection,
    pub(in crate::viewport) transparency: Option<IndexedTransparency>,
    pub(in crate::viewport) indexed_blend: Option<IndexedTransparency>,
    pub(in crate::viewport) indexed_motion: bool,
}

fn target_supported(render: &RenderDevice) -> bool {
    render.color_format.is_srgb() && super::supported(&render.adapter, &render.device)
}

impl<'a> PreparedTemporal<'a> {
    pub(crate) fn frame(&self) -> Frame<'a> {
        self.request.frame
    }

    pub(crate) fn prepare(
        render: &mut RenderDevice,
        slot: &mut Option<Box<Temporal>>,
        extent: Extent,
        request: TemporalRequest<'a>,
    ) -> Result<Option<Self>> {
        let TemporalRequest {
            frame,
            vertices,
            hdr_motion,
            visualize_motion,
            ..
        } = request;
        if !frame.project_surfaces.is_empty() {
            if let Some(temporal) = slot {
                temporal.invalidate();
            }
            return Ok(None);
        }
        if frame.radiance_2d.is_some()
            || frame
                .visibility
                .is_some_and(|batch| batch.has_deforming_geometry())
        {
            return Ok(None);
        }
        let hdr_clip = if let Some(lighting) = frame.lighting {
            if frame.clear[3] != 1.0
                || !matches!(lighting.uniforms.settings[2], 0.0 | 8.0)
                || (!visualize_motion
                    && frame
                        .hdr_composition_draws()
                        .iter()
                        .any(Draw::writes_hdr_composition_depth)
                    && !depth_copy_supported(render))
            {
                return Ok(None);
            }
            let clip = Mat4::from_cols_array_2d(&lighting.uniforms.camera_matrix);
            let determinant = clip.determinant();
            if determinant.abs() < f32::MIN_POSITIVE
                || !determinant.is_finite()
                || !clip.inverse().is_finite()
            {
                return Ok(None);
            }
            Some(clip)
        } else {
            if !stream_supported(frame) {
                return Ok(None);
            }
            None
        };
        let hdr = hdr_clip.is_some();
        render.validate_frame(frame)?;
        ensure!(
            (if hdr { 0 } else { frame.vertices.len() }) == vertices.len(),
            "unpaired temporal vertices"
        );
        let indexed = frame.visibility.is_some();
        if let Some(motion) = hdr_motion {
            ensure!(
                frame
                    .lighting
                    .is_some_and(|lighting| motion.flat.len() == lighting.vertices.len())
                    && motion.materials.len() == frame.material_details.len()
                    && (!indexed || motion.materials.is_empty()),
                "unpaired HDR temporal vertices"
            );
        }
        let hdr_motion = hdr_motion.filter(|motion| {
            if indexed {
                !motion.flat.is_empty()
            } else {
                render.hdr_velocity_supported(frame)
            }
        });
        let reprojection = if indexed && hdr_motion.is_some() {
            if !render.indexed_hdr_motion_supported(frame, true) {
                return Ok(None);
            }
            HdrReprojection::Mixed
        } else if hdr_motion.is_some() {
            HdrReprojection::Stream
        } else if hdr && indexed && render.indexed_hdr_motion_supported(frame, false) {
            HdrReprojection::Indexed
        } else {
            HdrReprojection::Camera
        };
        let textured = frame.is_textured();
        if !hdr
            && (indexed && !IndexedTemporalPass::supported(render, frame, visualize_motion)
                || !indexed && textured && !materials_supported(render, frame, visualize_motion))
        {
            return Ok(None);
        }
        if slot.is_none() {
            if !target_supported(render) {
                return Ok(None);
            }
            *slot = Some(Box::new(Temporal::new(
                &render.device,
                extent,
                depth_copy_supported(render),
                render.color_format,
            )?));
        }
        let temporal = slot.as_mut().unwrap();
        if !hdr {
            render.release_static_local_shadows();
            render.release_opaque_ao_depth();
        }
        if visualize_motion {
            temporal.prepare_motion_display(&render.device)?;
        }
        let transparency = if hdr {
            let transparency = temporal.prepare_hdr(render, frame, visualize_motion)?;
            if reprojection == HdrReprojection::Stream
                && let Some(motion) = hdr_motion
            {
                temporal.prepare_hdr_motion(render, frame, motion)?;
            }
            if reprojection.writes_shade_motion() {
                temporal.prepare_indexed_hdr_motion(
                    render,
                    frame,
                    reprojection == HdrReprojection::Mixed,
                    visualize_motion,
                )?;
            }
            Some(transparency)
        } else if indexed {
            temporal.prepare_indexed(render, frame, visualize_motion)?
        } else {
            if let Some(paint) = frame.terrain {
                temporal.prepare_terrain(render, paint)?;
            }
            if textured {
                temporal.prepare_materials(render, frame, visualize_motion)?;
            }
            None
        };
        let indexed_blend = transparency.filter(|_| !hdr && render.has_temporal_indexed_blends());
        let indexed_motion = !hdr && indexed && temporal.indexed_motion_active();
        Ok(Some(Self {
            request,
            hdr_clip,
            hdr_motion,
            reprojection,
            transparency,
            indexed_blend,
            indexed_motion,
        }))
    }

    pub(crate) fn encode(
        &self,
        temporal: &mut Temporal,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        shade_submission: Option<&mut Option<IndexedShadeSubmission>>,
    ) -> Result<EncodedTemporal> {
        let TemporalRequest {
            frame,
            vertices,
            continuous,
            visualize_motion,
            ..
        } = self.request;
        if let Some(clip) = self.hdr_clip {
            temporal.encode_hdr(
                render,
                encoder,
                output,
                HdrInput {
                    frame,
                    motion: self.hdr_motion,
                    clip,
                    continuous,
                    reprojection: self.reprojection,
                    visualize_motion,
                },
                shade_submission.filter(|_| !visualize_motion),
            )
        } else {
            temporal.encode(
                render,
                encoder,
                output,
                Input {
                    frame,
                    vertices,
                    continuous,
                    indexed_blend: self.indexed_blend,
                    visualize_motion,
                },
            )
        }
    }
}

fn stream_supported(frame: Frame<'_>) -> bool {
    use zeph_rhi::AlphaMode;
    if frame.clear[3] != 1.0 {
        return false;
    }
    if let Some(batch) = frame.visibility {
        return frame.vertices.is_empty() && (!frame.draws.is_empty() || !batch.has_nonopaque());
    }
    !frame.vertices.is_empty()
        && frame.draws.iter().all(|draw| match draw.texture {
            Some(DrawTexture::Material { .. } | DrawTexture::DetailedMaterial { .. }) => true,
            None if draw.alpha == AlphaMode::Opaque => {
                let first = draw.first_vertex as usize;
                frame
                    .vertices
                    .get(first..first.saturating_add(draw.vertex_count as usize))
                    .is_some_and(|vertices| vertices.iter().all(|vertex| vertex.color[3] == 1.0))
            }
            _ => false,
        })
}
