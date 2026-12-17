use zeph_rhi::{AlphaMode, AntiAliasing, Frame, FrameOutput};

#[cfg(test)]
impl super::RenderDevice {
    pub(crate) fn compact_msaa_ao(&self) -> bool {
        self.lighting[1]
            .as_ref()
            .is_some_and(|lighting| lighting.reconstructs_ao())
    }
}

pub(super) fn eligible(
    frame: Frame<'_>,
    output: FrameOutput,
    aa: AntiAliasing,
    weighted: bool,
) -> bool {
    aa == AntiAliasing::Off
        && !weighted
        && matches!(
            output,
            FrameOutput::Surface | FrameOutput::Readback | FrameOutput::Color
        )
        && frame.lighting.is_some_and(|lighting| {
            lighting.uses_ao()
                && (!lighting.vertices.is_empty()
                    || !frame.material_details.is_empty()
                    || frame.visibility.is_some() && !frame.draws.is_empty())
        })
        && frame.draws.iter().all(|draw| {
            draw.is_hdr_overlay()
                || (draw.alpha == AlphaMode::Opaque && draw.lighting_material_bindings().is_some())
        })
}
