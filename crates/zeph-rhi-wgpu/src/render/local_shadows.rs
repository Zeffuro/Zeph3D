use anyhow::Result;
use zeph_rhi::{Extent, Frame, LocalShadowUpdate};

use super::RenderDevice;
use crate::lighting::Lighting;

impl RenderDevice {
    #[cfg(test)]
    pub(crate) fn local_shadow_update(&self) -> LocalShadowUpdate {
        self.lighting[0]
            .as_ref()
            .expect("prepared lighting")
            .local_shadow_update()
    }

    pub(super) fn prepare_local_shadow_atlas(
        &mut self,
        extent: Extent,
        frame: Frame<'_>,
        samples: u32,
    ) -> Result<LocalShadowUpdate> {
        let slot = &mut self.lighting[usize::from(samples > 1)];
        if slot.is_none() && frame.lighting.is_some() {
            *slot = Some(Lighting::new(
                &self.device,
                &self.queue,
                extent,
                self.color_format,
                samples,
                self.ray_shadows,
            )?);
        }
        let allow_static_depth = self.timing.is_none()
            || self
                .device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        let update = if let Some(lighting) = slot {
            let depth_copy_supported = self.local_depth_copy_supported;
            let update = lighting.prepare_local_shadows(
                &self.device,
                frame,
                &mut self.local_depth_copy_supported,
                allow_static_depth,
            )?;
            if depth_copy_supported && !self.local_depth_copy_supported {
                self.check_device()?;
            }
            update
        } else {
            LocalShadowUpdate::Redraw
        };
        if update == LocalShadowUpdate::Redraw {
            self.release_static_local_shadows();
        }
        Ok(update)
    }

    pub(crate) fn release_static_local_shadows(&mut self) {
        for lighting in self.lighting.iter_mut().flatten() {
            lighting.release_static_local_depth();
        }
        self.visibility.release_static_shadow_buffers();
    }
}
