use std::time::Instant;

use anyhow::Result;
use zeph_render::{
    Project,
    settings::{
        Capabilities, Category, DlssModel, FoliageDensityMode, FrameGeneration, FrameLimit,
        GraphicsPreset, RenderScale, Resolution, ResolvedSettings, SceneEffect, SettingId,
        SettingsPatch, SettingsUiAction, Upscaling, VSync, WindowMode,
    },
};
use zeph_rhi::{AntiAliasing, ReflexMode};
use zeph_ui::{Layer, menu::Menu};

use super::{Screen, graphics};
use crate::args::Args;

fn unavailable(
    id: SettingId,
    args: &Args,
    settings: &ResolvedSettings,
    caps: Capabilities,
) -> Option<&'static str> {
    if overridden(id, &args.launch_settings) {
        return Some("From CLI");
    }
    if args.launch_preset == GraphicsPreset::EngineDefaults
        || (args.launch_preset == GraphicsPreset::Highest
            && overridden(id, &SettingsPatch::default().highest_graphics()))
    {
        return Some("From launch preset");
    }
    if id == SettingId::Resolution && settings.window_mode.value == WindowMode::Borderless {
        return Some("Uses monitor size");
    }
    if !matches!(
        id,
        SettingId::AntiAliasing
            | SettingId::Upscaling
            | SettingId::RenderScale
            | SettingId::Reflex
            | SettingId::FrameGeneration
    ) {
        return id.unavailable(settings, caps).map(|reason| match id {
            SettingId::AmbientOcclusion | SettingId::Fog | SettingId::Bloom => "None in this scene",
            _ => reason,
        });
    }
    None
}

fn overridden(id: SettingId, patch: &SettingsPatch) -> bool {
    match id {
        SettingId::WindowMode => patch.window_mode.is_some(),
        SettingId::Resolution => patch.resolution.is_some(),
        SettingId::AntiAliasing => patch.anti_aliasing.is_some(),
        SettingId::AmbientOcclusion => patch.ambient_occlusion.is_some(),
        SettingId::Fog => patch.fog.is_some(),
        SettingId::Bloom => patch.bloom.is_some(),
        SettingId::Shadows => patch.shadows.is_some(),
        SettingId::FoliageDensity => patch.foliage_density.is_some(),
        SettingId::Upscaling => patch.upscaling.is_some(),
        SettingId::RenderScale => patch.render_scale.is_some(),
        SettingId::DlssModel => patch.dlss_model.is_some(),
        SettingId::Reflex => patch.reflex.is_some(),
        SettingId::FrameGeneration => patch.frame_generation.is_some(),
        SettingId::FrameLimit => patch.frame_limit.is_some(),
        SettingId::VSync => patch.vsync.is_some(),
    }
}

fn next<T: Copy + PartialEq>(current: Option<T>, values: &[T]) -> Option<T> {
    match current {
        None => values.first().copied(),
        Some(value) => values
            .iter()
            .position(|choice| *choice == value)
            .and_then(|index| values.get(index + 1))
            .copied(),
    }
}

impl Screen {
    fn capabilities(&self, args: &Args) -> Capabilities {
        Capabilities {
            windowed: true,
            taa: args.can_request_taa(),
            msaa4x: self.msaa4x.is_some_and(|(_, supported)| supported),
            ..self.scene_capabilities
        }
    }

    fn graphics_unavailable(
        &self,
        id: SettingId,
        settings: ResolvedSettings,
    ) -> Option<&'static str> {
        let availability = self.availability.unwrap_or_default();
        match id {
            SettingId::Upscaling if settings.upscaling.value == Upscaling::FsrQuality => {
                availability.fsr(self.scene_capabilities.fsr)
            }
            SettingId::Upscaling if settings.upscaling.value.is_xess() => {
                availability.xess(self.scene_capabilities.xess)
            }
            SettingId::Upscaling
                if matches!(
                    settings.upscaling.value,
                    Upscaling::DlssBalanced | Upscaling::DlssPerformance
                ) =>
            {
                availability.dlss_options(self.scene_capabilities.dlss)
            }
            SettingId::Upscaling
                if settings.upscaling.value == Upscaling::Off
                    && self.upscaling_choices().count() > 1 =>
            {
                None
            }
            SettingId::Upscaling => availability.dlss(self.scene_capabilities.dlss),
            SettingId::RenderScale if settings.upscaling.value.is_xess() => {
                availability.xess(self.scene_capabilities.xess)
            }
            SettingId::RenderScale | SettingId::DlssModel if settings.upscaling.value.is_dlss() => {
                availability.dlss_options(self.scene_capabilities.dlss)
            }
            SettingId::RenderScale => Some("Requires DLSS or XeSS"),
            SettingId::DlssModel => Some("Requires DLSS"),
            SettingId::Reflex => availability.reflex(),
            SettingId::FrameGeneration => {
                availability.frame_generation(settings, self.scene_capabilities.dlss)
            }
            SettingId::VSync => self.graphics.vsync_off_unavailable(),
            _ => None,
        }
    }

    fn upscaling_choices(&self) -> impl Iterator<Item = Upscaling> {
        let availability = self.availability.unwrap_or_default();
        Upscaling::DLSS
            .into_iter()
            .chain([Upscaling::FsrQuality])
            .chain(Upscaling::XESS)
            .chain([Upscaling::Off])
            .filter(move |choice| match choice {
                Upscaling::DlssQuality => availability.dlss(self.scene_capabilities.dlss).is_none(),
                Upscaling::DlssBalanced | Upscaling::DlssPerformance => availability
                    .dlss_options(self.scene_capabilities.dlss)
                    .is_none(),
                Upscaling::FsrQuality => availability.fsr(self.scene_capabilities.fsr).is_none(),
                Upscaling::Off => true,
                _ => availability.xess(self.scene_capabilities.xess).is_none(),
            })
    }

    pub(super) fn reset(&mut self, args: &Args, category: Option<Category>) {
        for id in SettingId::ALL {
            if category.is_some_and(|category| id.metadata().category != category)
                || overridden(id, &args.launch_settings)
            {
                continue;
            }
            match id {
                SettingId::WindowMode => self.draft.window_mode = None,
                SettingId::Resolution => self.draft.resolution = None,
                SettingId::AntiAliasing => self.draft.anti_aliasing = None,
                SettingId::AmbientOcclusion => self.draft.ambient_occlusion = None,
                SettingId::Fog => self.draft.fog = None,
                SettingId::Bloom => self.draft.bloom = None,
                SettingId::Shadows => self.draft.shadows = None,
                SettingId::FoliageDensity => self.draft.foliage_density = None,
                SettingId::Upscaling => self.draft.upscaling = None,
                SettingId::RenderScale => self.draft.render_scale = None,
                SettingId::DlssModel => self.draft.dlss_model = None,
                SettingId::Reflex => self.draft.reflex = None,
                SettingId::FrameGeneration => self.draft.frame_generation = None,
                SettingId::FrameLimit => self.draft.frame_limit = None,
                SettingId::VSync => self.draft.vsync = None,
            }
        }
        self.status.clear();
    }

    pub(super) fn cycle(&mut self, id: SettingId, args: &Args, project: &Project) {
        let caps = self.capabilities(args);
        let resolved = args.settings_for_user(project, &self.draft);
        if unavailable(id, args, &resolved, caps).is_some() {
            return;
        }
        let graphics_unavailable = self.graphics_unavailable(id, resolved).is_some();
        let effects = [SceneEffect::Off, SceneEffect::Authored];
        match id {
            SettingId::WindowMode => {
                self.draft.window_mode = next(
                    self.draft.window_mode,
                    &[WindowMode::Borderless, WindowMode::Windowed],
                );
            }
            SettingId::Resolution => {
                let choices = [(640, 480), (960, 600), (1280, 720), (1920, 1080)]
                    .map(|(width, height)| Resolution::new(width, height).unwrap());
                self.draft.resolution = next(self.draft.resolution, &choices);
            }
            SettingId::AntiAliasing => {
                let choices = AntiAliasing::ALL
                    .into_iter()
                    .filter(|value| match value {
                        AntiAliasing::Taa => caps.taa,
                        AntiAliasing::Msaa4x => caps.msaa4x,
                        _ => true,
                    })
                    .collect::<Vec<_>>();
                self.draft.anti_aliasing = next(self.draft.anti_aliasing, &choices);
            }
            SettingId::AmbientOcclusion => {
                self.draft.ambient_occlusion = next(self.draft.ambient_occlusion, &effects)
            }
            SettingId::Fog => self.draft.fog = next(self.draft.fog, &effects),
            SettingId::Bloom => self.draft.bloom = next(self.draft.bloom, &effects),
            SettingId::Shadows => self.draft.shadows = next(self.draft.shadows, &effects),
            SettingId::FoliageDensity => {
                self.draft.foliage_density = next(
                    self.draft.foliage_density,
                    &[FoliageDensityMode::Full, FoliageDensityMode::Authored],
                );
            }
            SettingId::Upscaling => {
                let choices = self.upscaling_choices().collect::<Vec<_>>();
                self.draft.upscaling = if choices.contains(&resolved.upscaling.value) {
                    next(self.draft.upscaling, &choices)
                } else {
                    Some(Upscaling::Off)
                };
            }
            SettingId::RenderScale if graphics_unavailable => return,
            SettingId::RenderScale => {
                let percent = resolved.render_scale.value.percent().unwrap_or(0);
                let next = [50, 59, 67, 75, 85, 100]
                    .into_iter()
                    .find(|&choice| choice > percent);
                self.draft.render_scale = Some(next.map_or(RenderScale::RECOMMENDED, |percent| {
                    RenderScale::from_percent(percent).unwrap()
                }));
            }
            SettingId::DlssModel if graphics_unavailable => return,
            SettingId::DlssModel => {
                self.draft.dlss_model = Some(
                    next(Some(resolved.dlss_model.value), &DlssModel::ALL).unwrap_or_default(),
                );
            }
            SettingId::Reflex => {
                self.draft.reflex = if graphics_unavailable {
                    Some(ReflexMode::Off)
                } else {
                    next(
                        self.draft.reflex,
                        &[ReflexMode::On, ReflexMode::Boost, ReflexMode::Off],
                    )
                };
            }
            SettingId::FrameGeneration => {
                self.draft.frame_generation = if graphics_unavailable {
                    Some(FrameGeneration::Off)
                } else {
                    next(
                        self.draft.frame_generation,
                        &[FrameGeneration::On, FrameGeneration::Off],
                    )
                };
            }
            SettingId::FrameLimit => {
                let current = resolved.frame_limit.value;
                let choices = FrameLimit::ALL;
                let index = choices
                    .iter()
                    .position(|choice| *choice == current)
                    .unwrap();
                self.draft.frame_limit = Some(choices[(index + 1) % choices.len()]);
            }
            SettingId::VSync => {
                self.draft.vsync = match resolved.vsync.value {
                    VSync::Off => Some(VSync::On),
                    VSync::On if !graphics_unavailable => Some(VSync::Off),
                    VSync::On => return,
                };
            }
        }
        self.status.clear();
    }

    pub(super) fn update_widgets(
        &self,
        args: &Args,
        project: &Project,
        menu: &mut Menu,
        now: Instant,
    ) -> Result<()> {
        let layer = menu.ui().layer();
        if !matches!(layer, Layer::Settings | Layer::Confirm) {
            return Ok(());
        }
        let values = args.settings_for_user(project, &self.draft);
        let caps = self.capabilities(args);
        let mut detail = "";
        let actual_mode = args.window_mode();
        for &(widget, action) in &self.widgets {
            if let SettingsUiAction::Change(id) = action {
                let metadata = id.metadata();
                menu.set_hidden(widget, metadata.category != self.category)?;
                let locked = unavailable(id, args, &values, caps);
                let unavailable = self.graphics_unavailable(id, values);
                let disabled = locked.is_some()
                    || unavailable.is_some()
                        && match id {
                            SettingId::Upscaling => {
                                values.upscaling.value == Upscaling::Off
                                    && self.upscaling_choices().count() == 1
                            }
                            SettingId::RenderScale | SettingId::DlssModel => true,
                            SettingId::Reflex => values.reflex.value == ReflexMode::Off,
                            SettingId::FrameGeneration => {
                                values.frame_generation.value == FrameGeneration::Off
                            }
                            SettingId::VSync => values.vsync.value == VSync::On,
                            _ => false,
                        };
                menu.set_disabled(widget, disabled)?;
                let mut value = value_text(id, values);
                let active = self.graphics.active(id, actual_mode);
                let changed_active = active.as_ref().filter(|active| **active != value);
                if let Some(active) = changed_active {
                    value.push_str(&format!(" / {active}"));
                }
                let relaunch = args
                    .startup_settings()
                    .is_some_and(|startup| graphics::needs_relaunch(id, startup, values));
                let inactive = self.graphics.inactive_reason(id, values);
                let reason = locked
                    .or(unavailable)
                    .or(relaunch.then_some("Relaunch"))
                    .or(inactive);
                let short_reason = match reason {
                    Some(
                        "Suspended for this menu"
                        | "Last gameplay frame added no frames"
                        | "Awaiting eligible gameplay",
                    ) => None,
                    Some("Runtime or adapter failed initialization") => Some("Could not start"),
                    Some("Needs a perspective HDR view" | "Needs a perspective HDR scene") => {
                        Some("Needs HDR view")
                    }
                    Some("Frame Generation runtime missing" | "Reflex runtime missing") => {
                        Some("Runtime missing")
                    }
                    Some("Immediate presentation unavailable") => Some("Off unavailable"),
                    Some("Streamline requires VSync") => Some("Required by Streamline"),
                    reason => reason,
                };
                let title = metadata.label;
                let label = if let Some(reason) =
                    short_reason.filter(|reason| changed_active.is_none() || *reason == "Relaunch")
                {
                    if active.is_some()
                        || matches!(id, SettingId::RenderScale | SettingId::DlssModel)
                        || overridden(id, &args.launch_settings)
                    {
                        format!("{title}: {value} ({reason})")
                    } else {
                        format!("{title}: {reason}")
                    }
                } else if changed_active.is_none() && !overridden(id, &self.draft) {
                    format!("{title}: {value} (default)")
                } else {
                    format!("{title}: {value}")
                };
                menu.set_label(widget, label)?;
                if menu.ui().focus() == Some(widget) {
                    detail = reason.unwrap_or(metadata.help);
                }
            } else if action == SettingsUiAction::Keep {
                menu.set_disabled(
                    widget,
                    !self
                        .pending
                        .as_ref()
                        .is_some_and(|trial| trial.presented.is_some()),
                )?;
            } else if action == SettingsUiAction::Apply {
                menu.set_disabled(widget, self.draft == args.user_settings)?;
            } else if let SettingsUiAction::Category(category) = action {
                let active = category == self.category;
                let name = if category == Category::Display {
                    "Display"
                } else {
                    "Graphics"
                };
                menu.set_label(
                    widget,
                    if active {
                        format!("[ {name} ]")
                    } else {
                        name.into()
                    },
                )?;
            }
        }
        menu.set_label(self.labels.detail, detail.into())?;
        let preset = preset_label(args.has_settings_profile(), self.draft.is_empty());
        let status: &str = if let Some(widget) = self.labels.preset {
            menu.set_label(widget, preset.into())?;
            &self.status
        } else if self.status.is_empty() {
            preset
        } else {
            &self.status
        };
        menu.set_label(self.labels.status, status.into())?;
        if let Some(trial) = &self.pending {
            let remaining = trial.deadline.saturating_duration_since(now);
            let seconds = remaining.as_millis().div_ceil(1000);
            menu.set_label(
                self.labels.confirmation,
                format!("Reverting in {seconds} seconds"),
            )?;
        }
        Ok(())
    }
}

fn preset_label(profile_selected: bool, inherited: bool) -> &'static str {
    match (profile_selected, inherited) {
        (false, true) => "Project defaults",
        (false, false) => "Project (Custom)",
        (true, true) => "Profile defaults",
        (true, false) => "Profile (Custom)",
    }
}

fn value_text(id: SettingId, values: ResolvedSettings) -> String {
    let effect = |value| match value {
        SceneEffect::Authored => "Authored",
        SceneEffect::Off => "Off",
    };
    match id {
        SettingId::WindowMode => match values.window_mode.value {
            WindowMode::Windowed => "Windowed".into(),
            WindowMode::Borderless => "Borderless".into(),
        },
        SettingId::Resolution => values.resolution.value.map_or_else(
            || "Auto".into(),
            |resolution| {
                let size = resolution.extent();
                format!("{}x{}", size.width, size.height)
            },
        ),
        SettingId::AntiAliasing => values.anti_aliasing.value.as_str().to_ascii_uppercase(),
        SettingId::AmbientOcclusion => effect(values.ambient_occlusion.value).into(),
        SettingId::Fog => effect(values.fog.value).into(),
        SettingId::Bloom => effect(values.bloom.value).into(),
        SettingId::Shadows => effect(values.shadows.value).into(),
        SettingId::FoliageDensity => values.foliage_density.value.label().into(),
        SettingId::Upscaling => values.upscaling.value.label().into(),
        SettingId::RenderScale => values.render_scale.value.label(),
        SettingId::DlssModel => values.dlss_model.value.label().into(),
        SettingId::Reflex => graphics::reflex_label(values.reflex.value).into(),
        SettingId::FrameGeneration => values.frame_generation.value.label().into(),
        SettingId::FrameLimit => values.frame_limit.value.label().into(),
        SettingId::VSync => values.vsync.value.label().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_settings_preset_identifies_defaults_and_overrides() {
        assert_eq!(preset_label(false, true), "Project defaults");
        assert_eq!(preset_label(false, false), "Project (Custom)");
        assert_eq!(preset_label(true, true), "Profile defaults");
        assert_eq!(preset_label(true, false), "Profile (Custom)");
    }
}
