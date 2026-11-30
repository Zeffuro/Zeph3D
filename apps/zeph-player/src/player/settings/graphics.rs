use zeph_render::settings::{
    FrameGeneration, ResolvedSettings, SettingId, Upscaling, VSync, WindowMode,
};
use zeph_rhi::{AntiAliasing, ReflexMode, Renderer};

use crate::args::Args;

#[derive(Clone, Copy, Default)]
pub(super) struct State {
    aa: AntiAliasing,
    upscaling: Upscaling,
    configured_upscaling: Upscaling,
    reflex: ReflexMode,
    generation: Option<Generation>,
    vsync_off: bool,
    vsync_off_unavailable: Option<&'static str>,
}

#[derive(Clone, Copy)]
enum Generation {
    Paused,
    NoFrames,
    Waiting,
}

impl State {
    pub(super) fn read(renderer: &dyn Renderer, configured_upscaling: Upscaling) -> Self {
        Self {
            aa: renderer.anti_aliasing(),
            upscaling: if renderer.upscaling_active() {
                configured_upscaling
            } else {
                Upscaling::Off
            },
            configured_upscaling,
            reflex: renderer.reflex_mode(),
            generation: renderer.generated_frames().map(|_| {
                match renderer.last_gameplay_frame_generated() {
                    Some(true) => Generation::Paused,
                    Some(false) => Generation::NoFrames,
                    None => Generation::Waiting,
                }
            }),
            vsync_off: !renderer.vsync_enabled(),
            vsync_off_unavailable: renderer.vsync_off_unavailable(),
        }
    }

    pub(super) fn active(self, id: SettingId, window_mode: WindowMode) -> Option<String> {
        Some(match id {
            SettingId::AntiAliasing if self.upscaling != Upscaling::Off => "Upscaled".into(),
            SettingId::AntiAliasing => self.aa.as_str().to_ascii_uppercase(),
            SettingId::Upscaling => self.upscaling.label().into(),
            SettingId::Reflex => reflex_label(self.reflex).into(),
            SettingId::VSync => if self.vsync_off {
                VSync::Off
            } else {
                VSync::On
            }
            .label()
            .into(),
            SettingId::FrameGeneration => match (self.generation, window_mode) {
                (Some(Generation::Paused), WindowMode::Borderless) => "Paused",
                (Some(Generation::NoFrames), WindowMode::Borderless) => "Idle",
                (Some(Generation::Waiting), WindowMode::Borderless) => "Waiting",
                _ => "Off",
            }
            .into(),
            _ => return None,
        })
    }

    pub(super) fn inactive_reason(
        self,
        id: SettingId,
        values: ResolvedSettings,
    ) -> Option<&'static str> {
        match id {
            SettingId::Upscaling
                if values.upscaling.value != Upscaling::Off && self.upscaling == Upscaling::Off =>
            {
                if self.configured_upscaling == Upscaling::Off {
                    Some("Runtime or adapter failed initialization")
                } else {
                    Some("Needs a perspective HDR view")
                }
            }
            SettingId::Reflex if values.reflex.value != self.reflex => {
                Some("Runtime or adapter failed initialization")
            }
            SettingId::FrameGeneration if values.frame_generation.value == FrameGeneration::On => {
                match self.generation {
                    Some(Generation::Paused) => Some("Suspended for this menu"),
                    Some(Generation::NoFrames) => Some("Last gameplay frame added no frames"),
                    Some(Generation::Waiting) => Some("Awaiting eligible gameplay"),
                    None => Some("Runtime or adapter failed initialization"),
                }
            }
            _ => None,
        }
    }

    pub(super) fn vsync_off_unavailable(self) -> Option<&'static str> {
        self.vsync_off_unavailable
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Availability {
    backend: Option<&'static str>,
    vulkan: bool,
    reflex: bool,
    dlss: bool,
    dlss_options: bool,
    xess: bool,
    generation: bool,
}

impl Availability {
    pub(super) fn detect(args: &Args) -> Self {
        if args.uses_vulkan_upscaling() {
            return Self {
                vulkan: true,
                dlss: zeph_rhi_wgpu::vulkan_dlss_runtime_available(),
                dlss_options: zeph_rhi_wgpu::dlss_options_runtime_available(true),
                ..Self::default()
            };
        }
        if !args.can_request_upscaling() || !zeph_rhi_wgpu::direct3d12_backend_allowed() {
            return Self {
                backend: Some("Needs Windows Vulkan or Direct3D 12"),
                ..Self::default()
            };
        }
        #[cfg(windows)]
        {
            let probe = zeph_rhi_wgpu::streamline_runtime_available;
            Self {
                backend: None,
                reflex: probe(false, false),
                dlss: probe(true, false),
                dlss_options: zeph_rhi_wgpu::dlss_options_runtime_available(false),
                xess: cfg!(target_arch = "x86_64")
                    && std::env::current_exe().is_ok_and(|exe| {
                        exe.parent().is_some_and(|parent| {
                            let runtime = parent.join("xess");
                            runtime.join("zeph_xess.dll").is_file()
                                && runtime.join("libxess.dll").is_file()
                        })
                    }),
                generation: probe(true, true),
                ..Self::default()
            }
        }
        #[cfg(not(windows))]
        Self::default()
    }

    pub(super) fn dlss(self, hdr: bool) -> Option<&'static str> {
        self.backend
            .or((!hdr).then_some("Needs a perspective HDR scene"))
            .or((!self.dlss).then_some("DLSS runtime missing"))
    }

    pub(super) fn dlss_options(self, hdr: bool) -> Option<&'static str> {
        self.dlss(hdr)
            .or((!self.dlss_options).then_some("Needs updated NVIDIA bridge"))
    }

    pub(super) fn fsr(self, hdr: bool) -> Option<&'static str> {
        self.backend
            .or(self.vulkan.then_some("FSR needs Direct3D 12"))
            .or((!hdr).then_some("Needs a perspective HDR scene"))
    }

    pub(super) fn xess(self, hdr: bool) -> Option<&'static str> {
        self.backend
            .or(self.vulkan.then_some("XeSS needs Direct3D 12"))
            .or((!hdr).then_some("Needs a perspective HDR scene"))
            .or((!self.xess).then_some("XeSS runtime missing"))
    }

    pub(super) fn reflex(self) -> Option<&'static str> {
        self.backend
            .or(self.vulkan.then_some("Reflex needs Direct3D 12"))
            .or((!self.reflex).then_some("Reflex runtime missing"))
    }

    pub(super) fn frame_generation(
        self,
        values: ResolvedSettings,
        hdr: bool,
    ) -> Option<&'static str> {
        self.backend
            .or(self.vulkan.then_some("Frame Generation needs Direct3D 12"))
            .or((values.window_mode.value != WindowMode::Borderless).then_some("Needs borderless"))
            .or((!values.upscaling.value.is_dlss()).then_some("Needs DLSS"))
            .or((values.reflex.value == ReflexMode::Off).then_some("Needs Reflex On or Boost"))
            .or(self.dlss(hdr))
            .or((!self.generation).then_some("Frame Generation runtime missing"))
    }
}

pub(super) fn needs_relaunch(
    id: SettingId,
    startup: ResolvedSettings,
    next: ResolvedSettings,
) -> bool {
    match id {
        SettingId::AntiAliasing => startup.anti_aliasing.value != next.anti_aliasing.value,
        SettingId::Upscaling => startup.upscaling.value != next.upscaling.value,
        SettingId::RenderScale => {
            (next.upscaling.value.is_xess() || next.upscaling.value.is_dlss())
                && startup.render_scale.value != next.render_scale.value
        }
        SettingId::DlssModel => {
            next.upscaling.value.is_dlss() && startup.dlss_model.value != next.dlss_model.value
        }
        SettingId::Reflex => startup.reflex.value != next.reflex.value,
        SettingId::FrameGeneration => {
            startup.frame_generation.value != next.frame_generation.value
                || (next.frame_generation.value == FrameGeneration::On
                    && startup.window_mode.value != WindowMode::Borderless
                    && next.window_mode.value == WindowMode::Borderless)
        }
        _ => false,
    }
}

pub(super) fn reflex_label(mode: ReflexMode) -> &'static str {
    match mode {
        ReflexMode::Off => "Off",
        ReflexMode::On => "On",
        ReflexMode::Boost => "Boost",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use std::{ffi::OsString, time::Instant};
    use zeph_asset::AssetId;
    use zeph_input::{ActionMap, Control, Device, DeviceKind, Event, GamepadControl, Key, Router};
    use zeph_render::{
        PlayerSettingsLabels, Project,
        settings::{
            Capabilities, Category, FrameLimit, RenderScale, SettingsLayers, SettingsPatch,
            SettingsUiAction,
        },
    };
    use zeph_ui::{Layer, menu::Menu};

    use crate::player::settings::Screen;

    const AVAILABLE: Availability = Availability {
        backend: None,
        vulkan: false,
        reflex: true,
        dlss: true,
        dlss_options: false,
        xess: true,
        generation: true,
    };

    #[test]
    fn xess_availability_requires_dx12_hdr_and_runtime() {
        assert_eq!(AVAILABLE.xess(true), None);
        assert_eq!(AVAILABLE.xess(false), Some("Needs a perspective HDR scene"));
        assert_eq!(
            Availability {
                vulkan: true,
                ..AVAILABLE
            }
            .xess(true),
            Some("XeSS needs Direct3D 12")
        );
        assert_eq!(
            Availability {
                xess: false,
                ..AVAILABLE
            }
            .xess(true),
            Some("XeSS runtime missing")
        );
    }

    #[test]
    fn dlss_quality_defaults_still_work_with_the_previous_bridge() {
        assert_eq!(AVAILABLE.dlss(true), None);
        assert_eq!(
            AVAILABLE.dlss_options(true),
            Some("Needs updated NVIDIA bridge")
        );
        assert_eq!(
            Availability {
                dlss_options: true,
                ..AVAILABLE
            }
            .dlss_options(true),
            None
        );
    }

    #[test]
    fn generation_needs_borderless_dlss_and_reflex_and_tracks_relaunch() {
        let patch = SettingsPatch {
            frame_generation: Some(FrameGeneration::On),
            ..Default::default()
        };
        let resolve = |patch: &SettingsPatch| {
            SettingsLayers {
                user: Some(patch),
                ..Default::default()
            }
            .effective()
        };
        let startup = resolve(&patch);
        assert_eq!(
            AVAILABLE.frame_generation(startup, true),
            Some("Needs borderless")
        );
        let patch = SettingsPatch {
            window_mode: Some(WindowMode::Borderless),
            ..patch
        };
        assert_eq!(
            AVAILABLE.frame_generation(resolve(&patch), true),
            Some("Needs DLSS")
        );
        let patch = SettingsPatch {
            upscaling: Some(Upscaling::DlssQuality),
            ..patch
        };
        assert_eq!(
            AVAILABLE.frame_generation(resolve(&patch), true),
            Some("Needs Reflex On or Boost")
        );
        let patch = SettingsPatch {
            reflex: Some(ReflexMode::On),
            ..patch
        };
        let next = resolve(&patch);
        assert_eq!(AVAILABLE.frame_generation(next, true), None);
        for mode in Upscaling::XESS {
            let xess = resolve(&SettingsPatch {
                upscaling: Some(mode),
                ..patch
            });
            assert_eq!(AVAILABLE.frame_generation(xess, true), Some("Needs DLSS"));
            assert!(needs_relaunch(SettingId::Upscaling, next, xess));
        }
        assert!(needs_relaunch(SettingId::FrameGeneration, startup, next));
        assert!(!needs_relaunch(SettingId::FrameGeneration, next, next));
        assert!(!needs_relaunch(SettingId::FrameGeneration, next, startup));
    }

    #[test]
    fn graphics_menu_keyboard_and_controller_stage_nvidia_modes() -> Result<()> {
        for controls in [
            [
                Key::Escape,
                Key::Enter,
                Key::ArrowDown,
                Key::ArrowRight,
                Key::ArrowUp,
            ]
            .map(Control::Keyboard),
            [
                GamepadControl::Cancel,
                GamepadControl::Confirm,
                GamepadControl::Down,
                GamepadControl::Right,
                GamepadControl::Up,
            ]
            .map(Control::Gamepad),
        ] {
            let [back, select, down, right, up] = controls;
            let mut menu = Menu::new(serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../projects/showcase/assets/ui/player-settings.json"
            )))?)?;
            let project = Project::read_manifest(
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../projects/showcase/project.json"
                ))
                .as_slice(),
            )?;
            let labels = PlayerSettingsLabels {
                detail: 31,
                status: 32,
                confirmation: 43,
                preset: Some(37),
            };
            let preferences = tempfile::tempdir()?;
            let mut args = Args::parse(
                ["--window-mode", "borderless", "--player-settings"]
                    .into_iter()
                    .map(OsString::from)
                    .chain([preferences.path().join("settings.json").into()]),
            )?
            .unwrap();
            args.resolve_settings(&project)?;
            let mut screen = Screen::attach(
                &mut menu,
                labels,
                args.user_settings,
                Capabilities {
                    dlss: true,
                    fsr: true,
                    xess: true,
                    ..Default::default()
                },
            );
            screen.availability = Some(AVAILABLE);
            let mut router = Router::new(&ActionMap::default())?;
            for control in [back, down, select, right, select] {
                tap(&mut menu, &mut router, control)?;
            }
            assert_eq!(
                menu.drain_host_actions(),
                [(Layer::Settings, AssetId::parse("settings/graphics")?)]
            );
            screen.category = Category::Graphics;
            for (widget, id) in [
                (39, SettingId::Upscaling),
                (46, SettingId::Reflex),
                (47, SettingId::FrameGeneration),
                (48, SettingId::FrameLimit),
                (49, SettingId::VSync),
            ] {
                let action = AssetId::parse(format!("settings/change/{}", id.metadata().key))?;
                screen.update_widgets(&args, &project, &mut menu, Instant::now())?;
                for _ in 0..3 {
                    if menu.ui().focus() == Some(widget) {
                        break;
                    }
                    tap(&mut menu, &mut router, down)?;
                }
                assert_eq!(menu.ui().focus(), Some(widget));
                tap(&mut menu, &mut router, select)?;
                assert_eq!(
                    SettingsUiAction::from_id(action.as_str()),
                    Some(SettingsUiAction::Change(id))
                );
                assert_eq!(menu.drain_host_actions(), [(Layer::Settings, action)]);
                screen.cycle(id, &args, &project);
            }
            assert_eq!(screen.draft.upscaling, Some(Upscaling::DlssQuality));
            assert_eq!(screen.draft.reflex, Some(ReflexMode::On));
            assert_eq!(screen.draft.frame_generation, Some(FrameGeneration::On));
            assert_eq!(screen.draft.frame_limit, Some(FrameLimit::Fps30));
            assert_eq!(screen.draft.vsync, Some(VSync::Off));
            screen.update_widgets(&args, &project, &mut menu, Instant::now())?;
            menu.layout([640.0, 480.0], [0.0; 4])?;
            let label = |id| {
                menu.ui()
                    .document()
                    .nodes
                    .iter()
                    .find(|node| node.id == id)
                    .unwrap()
                    .text
                    .as_str()
            };
            assert!(label(39).contains("DLSS Quality / Off (Relaunch)"));
            assert!(label(46).contains("On / Off (Relaunch)"));
            assert!(label(47).contains("On / Off (Relaunch)"));
            assert!(label(48).contains("30 FPS"));
            assert!(label(49).contains("Off / On"));
            assert!(
                label(61).contains("Render scale: SDK recommended (Needs updated NVIDIA bridge)"),
                "{}",
                label(61)
            );
            for id in [35, 38, 48, 49, 60] {
                assert!(
                    menu.ui().items().iter().any(|item| {
                        item.id == id && item.rect.intersect(item.clip) == item.rect
                    })
                );
            }

            for mode in [Upscaling::FsrQuality].into_iter().chain(Upscaling::XESS) {
                screen.cycle(SettingId::Upscaling, &args, &project);
                assert_eq!(screen.draft.upscaling, Some(mode));
                assert_eq!(screen.draft.reflex, Some(ReflexMode::On));
                assert_eq!(screen.draft.frame_generation, Some(FrameGeneration::On));
            }
            screen.update_widgets(&args, &project, &mut menu, Instant::now())?;
            assert!(menu.ui().document().nodes.iter().any(|node| {
                node.id == 39 && node.text.contains("XeSS Performance / Off (Relaunch)")
            }));
            for _ in 0..4 {
                if menu.ui().focus() == Some(61) {
                    break;
                }
                tap(&mut menu, &mut router, up)?;
            }
            assert_eq!(menu.ui().focus(), Some(61));
            tap(&mut menu, &mut router, select)?;
            assert_eq!(
                menu.drain_host_actions(),
                [(
                    Layer::Settings,
                    AssetId::parse("settings/change/render_scale")?
                )]
            );
            screen.cycle(SettingId::RenderScale, &args, &project);
            assert_eq!(
                screen.draft.render_scale.and_then(RenderScale::percent),
                Some(50)
            );
            screen.update_widgets(&args, &project, &mut menu, Instant::now())?;
            assert!(menu.ui().document().nodes.iter().any(|node| {
                node.id == 61 && node.text.contains("Render scale: 50% (Relaunch)")
            }));

            screen.availability = Some(Availability {
                dlss: false,
                reflex: false,
                xess: false,
                generation: false,
                ..AVAILABLE
            });
            screen.update_widgets(&args, &project, &mut menu, Instant::now())?;
            screen.cycle(SettingId::FrameGeneration, &args, &project);
            screen.cycle(SettingId::Reflex, &args, &project);
            screen.cycle(SettingId::Upscaling, &args, &project);
            assert_eq!(screen.draft.upscaling, Some(Upscaling::Off));
            screen.cycle(SettingId::RenderScale, &args, &project);
            assert_eq!(
                screen.draft.render_scale.and_then(RenderScale::percent),
                Some(50)
            );
            assert_eq!(screen.draft.reflex, Some(ReflexMode::Off));
            assert_eq!(screen.draft.frame_generation, Some(FrameGeneration::Off));

            screen.graphics.vsync_off_unavailable = Some("Streamline requires VSync");
            screen.cycle(SettingId::VSync, &args, &project);
            assert_eq!(screen.draft.vsync, Some(VSync::On));
            screen.cycle(SettingId::VSync, &args, &project);
            assert_eq!(screen.draft.vsync, Some(VSync::On));
            screen.update_widgets(&args, &project, &mut menu, Instant::now())?;
            menu.layout([640.0, 480.0], [0.0; 4])?;
            assert!(
                menu.ui()
                    .items()
                    .iter()
                    .any(|item| item.id == 49 && !item.enabled)
            );
        }
        Ok(())
    }

    fn tap(menu: &mut Menu, router: &mut Router, control: Control) -> Result<()> {
        menu.layout([640.0, 480.0], [0.0; 4])?;
        for pressed in [true, false] {
            router.event(Event::Button {
                device: Device {
                    kind: match control {
                        Control::Keyboard(_) => DeviceKind::Keyboard,
                        Control::Gamepad(_) => DeviceKind::Gamepad,
                        Control::Touch(_) | Control::Mouse(_) => unreachable!(),
                    },
                    id: 0,
                },
                control,
                pressed,
                modifiers: Default::default(),
            })?;
            menu.route_actions(router)?;
        }
        Ok(())
    }
}
