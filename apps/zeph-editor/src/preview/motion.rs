use anyhow::Result;
use serde::Serialize;
use zeph_render::MotionFrame;
use zeph_rhi::{AlphaMode, Frame, LightingFrame, VISIBILITY_INDICES};

use super::PreviewTarget;

#[derive(Clone, Copy, Serialize)]
pub(crate) struct MotionReport {
    pub continuous: bool,
    pub vertices: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexed_template_indices: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexed_candidates: Option<usize>,
    #[serde(skip)]
    source: MotionSource,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MotionSource {
    Clip,
    LdrStream,
    LdrIndexed,
    HdrStream,
    HdrCamera,
    HdrIndexed,
}

impl MotionReport {
    pub(super) fn clip(vectors: &MotionFrame<'_>) -> Self {
        Self {
            continuous: vectors.continuous,
            vertices: vectors.vertices.len(),
            indexed_template_indices: None,
            indexed_candidates: None,
            source: MotionSource::Clip,
        }
    }

    fn hdr(
        frame: Frame<'_>,
        lighting: LightingFrame<'_>,
        source: MotionSource,
        continuous: bool,
    ) -> Self {
        let vertices = lighting.vertices.len()
            + if frame.visibility.is_none() {
                frame
                    .draws
                    .iter()
                    .filter(|draw| {
                        draw.alpha != AlphaMode::Blend
                            && draw.lighting_material_bindings().is_some()
                    })
                    .map(|draw| draw.vertex_count as usize)
                    .sum::<usize>()
            } else {
                0
            };
        Self::for_frame(frame, vertices, source, continuous)
    }

    fn for_frame(
        frame: Frame<'_>,
        vertices: usize,
        source: MotionSource,
        continuous: bool,
    ) -> Self {
        Self {
            continuous,
            vertices,
            indexed_template_indices: frame.visibility.map(|batch| {
                batch
                    .mesh()
                    .map_or(VISIBILITY_INDICES.len(), |mesh| mesh.indices().len())
            }),
            indexed_candidates: frame.visibility.map(|batch| batch.instance_count()),
            source,
        }
    }
}

pub(super) fn draw<T: PreviewTarget>(
    target: &mut T,
    frame: Frame<'_>,
    vectors: Option<&MotionFrame<'_>>,
    previous_report: Option<MotionReport>,
) -> Result<Option<(T::Output, MotionReport)>> {
    if let Some(lighting) = frame.lighting {
        return draw_hdr(target, frame, lighting, vectors, previous_report);
    }
    let (vertices, source, continuous) = if frame.visibility.is_some() {
        let previous =
            previous_report.is_some_and(|report| report.source == MotionSource::LdrIndexed);
        (
            vectors.map_or(&[][..], |vectors| vectors.vertices),
            MotionSource::LdrIndexed,
            previous && vectors.is_none_or(|vectors| vectors.continuous),
        )
    } else if let Some(vectors) = vectors.filter(|vectors| !vectors.diagnostic_compatible) {
        (
            vectors.vertices,
            MotionSource::LdrStream,
            vectors.continuous,
        )
    } else {
        return Ok(None);
    };
    Ok(target
        .draw_ldr_motion_debug(frame, vertices, continuous)?
        .map(|(output, continuous)| {
            let covered = frame
                .stream_draws()
                .iter()
                .filter(|draw| draw.alpha != AlphaMode::Blend && !draw.is_screen_overlay())
                .map(|draw| draw.vertex_count as usize)
                .sum();
            (
                output,
                MotionReport::for_frame(frame, covered, source, continuous),
            )
        }))
}

fn draw_hdr<T: PreviewTarget>(
    target: &mut T,
    frame: Frame<'_>,
    lighting: LightingFrame<'_>,
    vectors: Option<&MotionFrame<'_>>,
    previous_report: Option<MotionReport>,
) -> Result<Option<(T::Output, MotionReport)>> {
    let hdr = vectors.and_then(|vectors| vectors.hdr);
    let source = if hdr.is_some() {
        MotionSource::HdrStream
    } else if frame.visibility.is_some() {
        MotionSource::HdrIndexed
    } else {
        MotionSource::HdrCamera
    };
    let continuous = if hdr.is_some() {
        vectors.is_some_and(|vectors| vectors.continuous)
    } else {
        previous_report.is_some_and(|report| report.source == source)
    };
    Ok(target
        .draw_hdr_motion_debug(frame, hdr, continuous)?
        .map(|(output, continuous)| {
            (
                output,
                MotionReport::hdr(frame, lighting, source, continuous),
            )
        }))
}
