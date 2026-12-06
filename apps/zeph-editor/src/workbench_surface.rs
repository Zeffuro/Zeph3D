use eframe::{
    egui,
    egui_wgpu::{self, SurfaceConfig},
    wgpu,
};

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

#[cfg(windows)]
pub(super) fn run_native(
    title: &str,
    mut options: eframe::NativeOptions,
    create: eframe::AppCreator<'_>,
) -> eframe::Result {
    use egui_wgpu::WgpuSetup;

    let WgpuSetup::CreateNew(setup) = &options.wgpu_options.wgpu_setup else {
        return eframe::run_native(title, options, create);
    };
    let backends = setup.instance_descriptor.backends;
    if !prefer_dx12(backends, std::env::var_os("WGPU_BACKEND").is_some()) {
        return eframe::run_native(title, options, create);
    }

    // Let wgpu initialize Direct3D 12 before loading Vulkan's implicit layers.
    let mut first_options = options.clone();
    if let WgpuSetup::CreateNew(setup) = &mut first_options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = wgpu::Backends::DX12;
    }
    let mut create = Some(create);
    let mut software = false;
    let first = eframe::run_native(
        title,
        first_options,
        Box::new(|context| {
            if context.wgpu_render_state.as_ref().is_some_and(|render| {
                render.adapter.get_info().device_type == wgpu::DeviceType::Cpu
            }) {
                software = true;
                return Err("Direct3D 12 selected a software adapter".into());
            }
            create.take().expect("editor creator is called once")(context)
        }),
    );
    if let (Some(backends), Some(create)) = (startup_fallback(backends, &first, software), create) {
        if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
            setup.instance_descriptor.backends = backends;
        }
        return eframe::run_native(title, options, create);
    }
    first
}

fn prefer_dx12(backends: wgpu::Backends, explicit_backend: bool) -> bool {
    !explicit_backend && backends.contains(wgpu::Backends::DX12) && backends != wgpu::Backends::DX12
}

fn startup_fallback(
    backends: wgpu::Backends,
    first: &eframe::Result,
    software: bool,
) -> Option<wgpu::Backends> {
    if software && matches!(first, Err(eframe::Error::AppCreation(_))) {
        // Let normal adapter selection keep software available as a last resort.
        Some(backends)
    } else if matches!(first, Err(eframe::Error::Wgpu(_))) {
        let fallback = backends - wgpu::Backends::DX12;
        (!fallback.is_empty()).then_some(fallback)
    } else {
        None
    }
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
    fn default_startup_prefers_dx12_only_among_available_choices() {
        let backends = wgpu::Backends::DX12 | wgpu::Backends::VULKAN | wgpu::Backends::GL;
        assert!(prefer_dx12(backends, false));
        assert!(!prefer_dx12(backends, true));
        assert!(!prefer_dx12(wgpu::Backends::VULKAN, false));
        assert!(!prefer_dx12(wgpu::Backends::DX12, false));
    }

    #[test]
    fn startup_fallback_preserves_available_backends_and_app_errors() {
        let backends = wgpu::Backends::DX12 | wgpu::Backends::VULKAN | wgpu::Backends::GL;
        let graphics_error = Err(eframe::Error::Wgpu(
            egui_wgpu::WgpuError::NoSurfaceFormatsAvailable,
        ));
        let app_error = Err(eframe::Error::AppCreation("app creation failed".into()));
        assert_eq!(
            startup_fallback(backends, &graphics_error, false),
            Some(backends - wgpu::Backends::DX12)
        );
        assert_eq!(
            startup_fallback(wgpu::Backends::DX12, &graphics_error, false),
            None
        );
        assert_eq!(startup_fallback(backends, &app_error, false), None);
        assert_eq!(startup_fallback(backends, &app_error, true), Some(backends));
        assert_eq!(startup_fallback(backends, &Ok(()), false), None);
    }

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
