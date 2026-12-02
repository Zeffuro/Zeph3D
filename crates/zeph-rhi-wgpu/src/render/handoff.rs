use super::{NativeUpscalers, RenderDevice};

impl RenderDevice {
    pub(crate) fn into_prepared(self) -> RenderDevice<()> {
        #[cfg(windows)]
        assert!(
            self.native.streamline.borrow().is_none()
                && self.native.vulkan_dlss.borrow().is_none()
                && self.native.dx12_upscaler.borrow().is_none(),
            "viewport handoff requires an unattached renderer"
        );
        self.with_native(())
    }
}

impl RenderDevice<()> {
    pub(crate) fn into_render_device(self) -> RenderDevice {
        self.with_native(NativeUpscalers::default())
    }
}

impl<N> RenderDevice<N> {
    fn with_native<M>(self, native: M) -> RenderDevice<M> {
        let Self {
            native: previous_native,
            adapter,
            adapter_name,
            driver_info,
            device,
            queue,
            timing,
            device_lost,
            pipelines,
            project_surfaces,
            color_format,
            requested_aa,
            anti_aliasing,
            multisampled_color,
            fxaa,
            weighted_support,
            weighted_temporal_ldr_supported,
            weighted,
            lighting,
            terrain,
            radiance_2d,
            radiance_3d,
            local_depth_copy_supported,
            ray_shadows,
            visibility,
            visibility_capacity,
            textures,
            vertices,
            detail_vertices,
            material_uvs,
        } = self;
        drop(previous_native);
        RenderDevice {
            native,
            adapter,
            adapter_name,
            driver_info,
            device,
            queue,
            timing,
            device_lost,
            pipelines,
            project_surfaces,
            color_format,
            requested_aa,
            anti_aliasing,
            multisampled_color,
            fxaa,
            weighted_support,
            weighted_temporal_ldr_supported,
            weighted,
            lighting,
            terrain,
            radiance_2d,
            radiance_3d,
            local_depth_copy_supported,
            ray_shadows,
            visibility,
            visibility_capacity,
            textures,
            vertices,
            detail_vertices,
            material_uvs,
        }
    }
}
