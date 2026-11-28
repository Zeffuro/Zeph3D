use eframe::{egui, egui_wgpu::SurfaceConfig, wgpu};

#[cfg(windows)]
pub(super) fn configure(options: &mut eframe::egui_wgpu::WgpuConfiguration) {
    options.native_surface_config =
        Some(std::sync::Arc::new(|viewport, adapter, surface, base| {
            select_config(viewport, adapter.get_info().backend, base, || {
                surface
                    .get_capabilities(adapter)
                    .present_modes
                    .contains(&wgpu::PresentMode::Mailbox)
            })
        }));
}

fn select_config(
    viewport: egui::ViewportId,
    backend: wgpu::Backend,
    base: SurfaceConfig,
    supports_mailbox: impl FnOnce() -> bool,
) -> SurfaceConfig {
    if viewport == egui::ViewportId::ROOT && backend == wgpu::Backend::Vulkan && supports_mailbox()
    {
        SurfaceConfig {
            present_mode: wgpu::PresentMode::Mailbox,
            desired_maximum_frame_latency: Some(2),
        }
    } else {
        base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailbox_is_used_only_by_supported_vulkan_root_surfaces() {
        let base = SurfaceConfig {
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: Some(1),
        };
        let root = egui::ViewportId::ROOT;
        let vulkan = wgpu::Backend::Vulkan;
        let selected = select_config(root, vulkan, base, || true);
        assert_eq!(selected.present_mode, wgpu::PresentMode::Mailbox);
        assert_eq!(selected.desired_maximum_frame_latency, Some(2));

        let detached = egui::ViewportId::from_hash_of("Project Settings");
        for fallback in [
            select_config(root, vulkan, base, || false),
            select_config(root, wgpu::Backend::Dx12, base, || unreachable!()),
            select_config(detached, vulkan, base, || unreachable!()),
        ] {
            assert_eq!(fallback.present_mode, base.present_mode);
            assert_eq!(
                fallback.desired_maximum_frame_latency,
                base.desired_maximum_frame_latency
            );
        }
    }
}
