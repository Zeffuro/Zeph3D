use std::sync::Arc;

#[cfg(windows)]
use anyhow::Context;
use anyhow::Result;
use winit::{
    dpi::{LogicalSize, PhysicalSize, Size},
    event_loop::ActiveEventLoop,
    window::{Fullscreen, Window},
};
use zeph_render::settings::{FrameGeneration, Upscaling, VSync, WindowMode};
use zeph_rhi::{AntiAliasing, Options, ReflexMode, Renderer};

use crate::args::Backend;

use super::{Output, Player, WindowTextures, as_extent, startup, ui};

impl Player {
    fn open_wgpu(
        &self,
        window: Arc<Window>,
        options: Options,
    ) -> Result<(zeph_rhi_wgpu::WgpuRenderer, Upscaling)> {
        if self.args.uses_vulkan_upscaling() {
            if let Some(renderer) = self.try_vulkan_dlss(window.clone(), options) {
                return Ok((renderer, self.args.upscaling()));
            }
            return Ok((
                zeph_rhi_wgpu::WgpuRenderer::new(window, options)?,
                Upscaling::Off,
            ));
        }
        #[cfg(windows)]
        {
            use zeph_rhi_wgpu::XessMode;

            let lighting = self.project.scenes[self.scene.scene_index()].is_lighting();
            let dlss = lighting.then(|| self.dlss_settings()).flatten();
            let fsr = lighting && self.args.upscaling() == Upscaling::FsrQuality;
            let xess = if lighting && zeph_rhi_wgpu::direct3d12_backend_allowed() {
                match self.args.upscaling() {
                    Upscaling::XessQuality => Some(XessMode::Quality),
                    Upscaling::XessBalanced => Some(XessMode::Balanced),
                    Upscaling::XessPerformance => Some(XessMode::Performance),
                    _ => None,
                }
            } else {
                None
            };
            let frame_generation = self.args.frame_generation() == FrameGeneration::On
                && dlss.is_some()
                && self.args.reflex() != ReflexMode::Off
                && self
                    .args
                    .startup_settings()
                    .is_some_and(|settings| settings.window_mode.value == WindowMode::Borderless);
            if dlss.is_some() || self.args.reflex() != ReflexMode::Off {
                match zeph_rhi_wgpu::WgpuRenderer::new_with_streamline_settings(
                    window.clone(),
                    options,
                    dlss,
                    self.args.reflex(),
                    frame_generation,
                    self.project.streamline_identity(),
                ) {
                    Ok(mut renderer) => {
                        let upscaling = if fsr {
                            match renderer.enable_fsr() {
                                Ok(()) => Upscaling::FsrQuality,
                                Err(error) => {
                                    eprintln!("FidelityFX unavailable: {error:#}");
                                    Upscaling::Off
                                }
                            }
                        } else if let Some(mode) = xess {
                            match renderer.enable_xess(mode, self.args.render_scale().percent()) {
                                Ok(()) => self.args.upscaling(),
                                Err(error) => {
                                    eprintln!("XeSS unavailable: {error:#}");
                                    Upscaling::Off
                                }
                            }
                        } else if renderer.dlss_enabled() {
                            self.args.upscaling()
                        } else {
                            Upscaling::Off
                        };
                        return Ok((renderer, upscaling));
                    }
                    Err(error) => eprintln!("Streamline unavailable: {error:#}"),
                }
            }
            if fsr {
                match zeph_rhi_wgpu::WgpuRenderer::new_with_fsr(window.clone(), options) {
                    Ok(renderer) => return Ok((renderer, Upscaling::FsrQuality)),
                    Err(error) => eprintln!("FidelityFX unavailable: {error:#}"),
                }
            }
            if let Some(mode) = xess {
                match zeph_rhi_wgpu::WgpuRenderer::new_with_xess(
                    window.clone(),
                    options,
                    mode,
                    self.args.render_scale().percent(),
                ) {
                    Ok(renderer) => return Ok((renderer, self.args.upscaling())),
                    Err(error) => eprintln!("XeSS unavailable: {error:#}"),
                }
            }
        }
        Ok((
            zeph_rhi_wgpu::WgpuRenderer::new(window, options)?,
            Upscaling::Off,
        ))
    }

    fn try_vulkan_dlss(
        &self,
        _window: Arc<Window>,
        _options: Options,
    ) -> Option<zeph_rhi_wgpu::WgpuRenderer> {
        #[cfg(windows)]
        if self.args.ascii.is_none()
            && self.project.scenes[self.scene.scene_index()].is_lighting()
            && let Some(settings) = self.dlss_settings()
        {
            match zeph_rhi_wgpu::WgpuRenderer::new_with_vulkan_dlss_settings(
                _window,
                _options,
                settings,
                self.project.streamline_identity(),
            ) {
                Ok(renderer) => return Some(renderer),
                Err(error) => eprintln!("Vulkan DLSS unavailable: {error:#}"),
            }
        }
        None
    }

    #[cfg(windows)]
    fn dlss_settings(&self) -> Option<zeph_rhi_wgpu::DlssSettings> {
        use zeph_render::settings::DlssModel;
        use zeph_rhi_wgpu::{DlssMode, DlssModel as RuntimeModel, DlssSettings};

        let mode = match self.args.upscaling() {
            Upscaling::DlssQuality => DlssMode::Quality,
            Upscaling::DlssBalanced => DlssMode::Balanced,
            Upscaling::DlssPerformance => DlssMode::Performance,
            _ => return None,
        };
        let resolved = self.args.startup_settings()?;
        let model = match resolved.dlss_model.value {
            DlssModel::Auto => RuntimeModel::Auto,
            DlssModel::PresetJ => RuntimeModel::PresetJ,
            DlssModel::PresetK => RuntimeModel::PresetK,
            DlssModel::PresetM => RuntimeModel::PresetM,
        };
        Some(DlssSettings {
            mode,
            model,
            requested_percent: resolved.render_scale.value.percent(),
        })
    }

    fn open_wgpu_renderer(&self, window: Arc<Window>) -> Result<(Box<dyn Renderer>, Upscaling)> {
        let options = self.args.graphics;
        if let Some(source) = self.args.ascii {
            return Ok((
                Box::new(zeph_rhi_wgpu::WgpuRenderer::new_with_ascii_source(
                    window, options, source,
                )?),
                Upscaling::Off,
            ));
        }
        let (renderer, upscaling) = self.open_wgpu(window, options)?;
        Ok((Box::new(renderer), upscaling))
    }

    fn open_vulkan_renderer(&self, window: Arc<Window>) -> Result<(Box<dyn Renderer>, Upscaling)> {
        let options = self.args.graphics;
        if let Some(renderer) = self.try_vulkan_dlss(window.clone(), options) {
            return Ok((Box::new(renderer), self.args.upscaling()));
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            use zeph_rhi_vulkan::VulkanRenderer;

            let renderer = match self.args.ascii {
                Some(source) => VulkanRenderer::new_with_ascii_source(window, options, source)?,
                None => VulkanRenderer::new(window, options)?,
            };
            Ok((Box::new(renderer), Upscaling::Off))
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        anyhow::bail!("native Vulkan is unavailable on this platform. Try --backend wgpu.");
    }

    pub(super) fn open_window(&mut self, events: &ActiveEventLoop) -> Result<Output> {
        let size = self.args.render_size.map_or_else(
            || Size::Logical(LogicalSize::new(960.0, 600.0)),
            |extent| Size::Physical(PhysicalSize::new(extent.width, extent.height)),
        );
        let fullscreen = match self.args.window_mode() {
            WindowMode::Windowed => None,
            WindowMode::Borderless => Some(Fullscreen::Borderless(None)),
        };
        let attributes = Window::default_attributes()
            .with_title(self.title())
            .with_window_icon(Some(self.window_icon.clone()))
            .with_inner_size(size)
            .with_fullscreen(fullscreen);
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::WindowAttributesExtWindows;

            attributes.with_taskbar_icon(Some(self.window_icon.clone()))
        };
        let window = Arc::new(events.create_window(attributes)?);
        let options = self.args.graphics;
        let (mut renderer, upscaling): (Box<dyn Renderer>, _) = match self.args.backend {
            Backend::Wgpu => self.open_wgpu_renderer(window.clone())?,
            Backend::Vulkan => match self.open_vulkan_renderer(window.clone()) {
                #[cfg(windows)]
                Err(error) if self.args.can_fallback_to_direct3d12() => {
                    eprintln!("Native Vulkan startup failed. Trying Direct3D 12: {error:#}");
                    let renderer = zeph_rhi_wgpu::WgpuRenderer::new_direct3d12(
                        window.clone(),
                        options,
                        self.args.ascii,
                    )
                    .with_context(|| {
                        format!("Direct3D 12 startup failed after native Vulkan failed: {error:#}")
                    })?;
                    self.args.backend = Backend::Wgpu;
                    window.set_title(&self.title());
                    (Box::new(renderer), Upscaling::Off)
                }
                result => result?,
            },
        };
        let effective = renderer.anti_aliasing();
        let aa = if upscaling != Upscaling::Off {
            upscaling.label()
        } else if options.anti_aliasing == AntiAliasing::Taa {
            "taa requested"
        } else {
            crate::offscreen::report_anti_aliasing(options.anti_aliasing, effective);
            effective.as_str()
        };
        let requested_upscaling = self.args.upscaling();
        if requested_upscaling.is_xess() {
            println!(
                "Upscaling requested={} configured={}",
                requested_upscaling.as_str(),
                upscaling.as_str()
            );
        } else if requested_upscaling != Upscaling::Off {
            println!(
                "Upscaling requested={} effective={}",
                requested_upscaling.as_str(),
                upscaling.as_str()
            );
        }
        if self.args.reflex() != ReflexMode::Off {
            println!(
                "Reflex requested={} effective={}",
                self.args.reflex().as_str(),
                renderer.reflex_mode().as_str()
            );
        }
        if self.args.frame_generation() == FrameGeneration::On {
            let available = renderer.generated_frames().is_some();
            println!(
                "Frame Generation requested={} available={available}",
                self.args.frame_generation().as_str()
            );
            if !available {
                eprintln!(
                    "Frame Generation requires supported Direct3D 12 hardware, a borderless window, DLSS and Reflex On or Boost"
                );
            }
        }
        renderer.set_vsync(self.args.vsync() == VSync::On);
        println!(
            "Frame limit={} | VSync={}",
            self.args.frame_limit().label(),
            if renderer.vsync_enabled() {
                "On"
            } else {
                "Off"
            },
        );
        if self.args.vsync() == VSync::Off
            && let Some(reason) = renderer.vsync_off_unavailable()
        {
            eprintln!("VSync Off unavailable: {reason}");
        }
        if self.args.frames.is_none()
            && self.args.ascii.is_none()
            && self.args.timing_output.is_none()
        {
            startup::show(renderer.as_mut(), as_extent(window.inner_size()));
        }
        let textures =
            WindowTextures::prepare(&self.args, &self.project, &self.scene, renderer.as_mut())?;
        println!(
            "{} on {} | {} | AA {aa}",
            self.args.backend.name(),
            renderer.adapter_name(),
            self.project.scenes[self.scene.scene_index()].id,
        );
        let focused = window.has_focus();
        window.request_redraw();
        Ok(Output {
            ime: ui::ImeState::default(),
            clipboard: ui::Clipboard::default(),
            renderer,
            upscaling,
            presented_upscaling: None,
            window,
            occluded: false,
            focused,
            cursor: None,
            character_orbit: Default::default(),
            shift_pressed: false,
            control_pressed: false,
            textures,
        })
    }
}
