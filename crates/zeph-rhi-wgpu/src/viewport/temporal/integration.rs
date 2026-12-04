use anyhow::{Result, ensure};
use glam::Mat4;
use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, Extent, Frame, HdrMotion, IndexedTransparency, MotionVertex,
    TemporalInput,
};

use crate::{
    render::{RenderDevice, temporal_pose_capacity},
    visibility::{IndexedShadeSubmission, IndexedTemporalPass, has_solid_ranges},
};

use super::{
    EncodedTemporal, HdrInput, HdrReprojection, Input, Temporal, depth_copy_supported,
    layers::indexed_opaque, materials_supported, sprite,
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
            if frame.visibility.is_some()
                && frame.stream_draws().iter().any(indexed_opaque)
                && frame.vertices.len() != vertices.len()
            {
                return Ok(None);
            }
            None
        };
        let hdr = hdr_clip.is_some();
        render.validate_frame(frame)?;
        ensure!(
            (if hdr { 0 } else { frame.vertices.len() }) == vertices.len()
                || !hdr
                    && frame.visibility.is_some()
                    && vertices.is_empty()
                    && !frame.stream_draws().iter().any(indexed_opaque),
            "unpaired temporal vertices"
        );
        let indexed = frame.visibility.is_some();
        let prior_bases = slot
            .as_ref()
            .filter(|_| request.continuous)
            .map_or(0, |temporal| {
                temporal.prior_indexed_basis_count(visualize_motion)
            });
        let has_basis = frame
            .visibility
            .and_then(|batch| batch.resident_instances())
            .is_some_and(|resident| !resident.bases().is_empty());
        let limits = render.device.limits();
        if has_basis
            && (frame.draws.is_empty()
                || limits.max_vertex_attributes < 14
                || limits.max_vertex_buffers < 3)
        {
            return Ok(None);
        }
        let affine_motion =
            indexed && has_solid_ranges(frame.draws) && (has_basis || prior_bases != 0);
        if affine_motion {
            let candidate_rows = frame.visibility.unwrap().instance_count() + 3 * prior_bases;
            if temporal_pose_capacity(&render.device, candidate_rows).is_none()
                || !render.indexed_pose_motion_supported(frame, prior_bases != 0)
            {
                return Ok(None);
            }
        }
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
            if !render.indexed_hdr_motion_supported(frame, true, prior_bases != 0) {
                return Ok(None);
            }
            HdrReprojection::Mixed
        } else if hdr_motion.is_some() {
            HdrReprojection::Stream
        } else if hdr
            && indexed
            && render.indexed_hdr_motion_supported(frame, false, prior_bases != 0)
        {
            HdrReprojection::Indexed
        } else if hdr && affine_motion {
            return Ok(None);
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
            render.release_unused_hdr_depth();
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
                    prior_bases,
                )?;
            }
            Some(transparency)
        } else if indexed {
            if let Some(paint) = frame.terrain {
                temporal.prepare_terrain(render, paint)?;
            }
            temporal.prepare_sprites(render, frame)?;
            if !visualize_motion && !frame.stream_draws().is_empty() {
                temporal.prepare_layers(render, frame)?;
            }
            temporal.prepare_indexed(render, frame, visualize_motion, prior_bases)?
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
    if frame.clear[3] != 1.0 {
        return false;
    }
    let vertices_for = |draw: &Draw| {
        let first = draw.first_vertex as usize;
        frame
            .vertices
            .get(first..first.saturating_add(draw.vertex_count as usize))
    };
    let opaque = |draw| {
        vertices_for(draw)
            .is_some_and(|vertices| vertices.iter().all(|vertex| vertex.color[3] == 1.0))
    };
    if let Some(batch) = frame.visibility {
        return (!frame.draws.is_empty() || !batch.has_nonopaque())
            && frame.material_details.is_empty()
            && frame.material_uvs.is_empty()
            && frame.stream_draws().iter().all(|draw| {
                draw.is_screen_overlay()
                    || draw.is_standard_world_blend()
                    || sprite::is_cutout(draw) && vertices_for(draw).is_some()
                    || draw.texture.is_none() && draw.alpha == AlphaMode::Opaque && opaque(draw)
            });
    }
    !frame.vertices.is_empty()
        && frame.draws.iter().all(|draw| match draw.texture {
            Some(DrawTexture::Material { .. } | DrawTexture::DetailedMaterial { .. }) => true,
            None if draw.alpha == AlphaMode::Opaque => opaque(draw),
            _ => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::{
        SPRITE_OUTLINE, TextureSlots, Vertex, VisibilityFrame, VisibilityMesh, VisibilityView,
    };

    #[test]
    fn indexed_temporal_rejects_nonopaque_colored_stream_vertices() -> Result<()> {
        let view = VisibilityView::new(Mat4::IDENTITY.to_cols_array_2d())?;
        let mesh = VisibilityMesh::new(
            vec![
                [-0.5, 0.0, 0.0, 1.0],
                [0.5, 0.0, 0.0, 1.0],
                [0.0, 0.5, 0.0, 1.0],
            ],
            vec![0, 1, 2],
        )?;
        let stream = [Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: None,
            alpha: AlphaMode::Opaque,
        }];
        let residents = zeph_rhi::ResidentVisibilityInstances::new(Vec::new())?;
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[Vertex {
                color: [1.0, 1.0, 1.0, 0.5],
                ..Default::default()
            }; 3],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: Some(
                VisibilityFrame::with_mesh(view, &mesh, &residents).with_stream_draws(&stream),
            ),
        };
        frame.validate()?;
        assert!(!stream_supported(frame));

        let sprites = [Draw {
            texture: Some(DrawTexture::Sprite(TextureSlots::default().insert(()))),
            ..stream[0]
        }];
        let cutout = Frame {
            visibility: frame
                .visibility
                .map(|view| view.with_stream_draws(&sprites)),
            ..frame
        };
        cutout.validate()?;
        assert!(stream_supported(cutout));
        assert!(stream_supported(Frame {
            vertices: &[Vertex {
                normal_roughness: [0.0, 0.0, 0.0, SPRITE_OUTLINE],
                ..Vertex::default()
            }; 3],
            ..cutout
        }));
        Ok(())
    }
}
