use anyhow::Result;
use zeph_rhi::{AntiAliasing, Extent, Frame, TemporalInput};

use crate::{
    render::RenderDevice,
    viewport::temporal::{PreparedTemporal, Temporal, TemporalRequest},
};

#[derive(Default)]
pub(super) struct TemporalTarget {
    history: Option<Box<Temporal>>,
    active: bool,
}

impl TemporalTarget {
    pub(super) fn request<'a>(
        render: &RenderDevice,
        frame: Frame<'a>,
        input: Option<TemporalInput<'a>>,
        continuous: bool,
    ) -> Option<TemporalRequest<'a>> {
        if render.requested_aa == AntiAliasing::Taa {
            TemporalRequest::from_input(frame, input, continuous)
        } else {
            None
        }
    }

    pub(super) fn prepare<'a>(
        &mut self,
        render: &mut RenderDevice,
        extent: Extent,
        request: TemporalRequest<'a>,
    ) -> Result<Option<PreparedTemporal<'a>>> {
        PreparedTemporal::prepare(render, &mut self.history, extent, request)
    }

    pub(super) fn encode(
        &mut self,
        prepared: PreparedTemporal<'_>,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        timed: bool,
    ) -> Result<u8> {
        let timing = render.timing.as_ref().filter(|_| timed);
        let frame = prepared.frame();
        if let Some(timing) = timing {
            timing.begin_interval(encoder);
        }
        let samples = prepared.encode(
            self.history.as_mut().expect("prepared temporal target"),
            render,
            encoder,
            output,
            None,
        )?;
        if let Some(timing) = timing {
            if let Some(lighting) = frame.lighting {
                timing.resolve_lighting_frame(
                    encoder,
                    lighting,
                    render.uses_visibility_compute(frame),
                    true,
                );
            } else {
                timing.end_interval(encoder);
            }
        }
        Ok(samples.samples)
    }

    pub(super) fn commit(&mut self) {
        self.history
            .as_mut()
            .expect("submitted temporal target")
            .commit();
        self.active = true;
    }

    pub(super) fn invalidate(&mut self) {
        if let Some(history) = &mut self.history {
            history.invalidate();
        }
        self.active = false;
    }

    pub(super) fn anti_aliasing(&self, render: &RenderDevice) -> AntiAliasing {
        if self.active {
            AntiAliasing::Taa
        } else {
            render.anti_aliasing
        }
    }
}
