use std::time::Instant;

use anyhow::Result;
use zeph_render::{
    Project,
    settings::{
        Capabilities, Category, FoliageDensityMode, Resolution, ResolvedSettings, SceneEffect,
        SettingId, SettingsPatch, Upscaling, WindowMode,
    },
};
use zeph_rhi::AntiAliasing;
use zeph_ui::{Layer, menu::Menu};

use super::Screen;
use crate::args::Args;

pub(super) const DISPLAY: u16 = 1;
pub(super) const GRAPHICS: u16 = 2;
pub(super) const RESET_CATEGORY: u16 = 3;
pub(super) const RESET_ALL: u16 = 4;
pub(super) const APPLY: u16 = 5;
pub(super) const KEEP: u16 = 6;
pub(super) const REVERT: u16 = 7;
pub(super) fn setting(action: u16) -> Option<SettingId> {
    Some(match action {
        16 => SettingId::WindowMode,
        17 => SettingId::Resolution,
        18 => SettingId::AntiAliasing,
        19 => SettingId::AmbientOcclusion,
        20 => SettingId::Fog,
        21 => SettingId::Bloom,
        22 => SettingId::FoliageDensity,
        23 => SettingId::Upscaling,
        _ => return None,
    })
}

fn unavailable(
    id: SettingId,
    args: &Args,
    settings: &ResolvedSettings,
    caps: Capabilities,
) -> Option<&'static str> {
    if overridden(id, &args.launch_settings) {
        return Some("From CLI");
    }
    if id == SettingId::Resolution && settings.window_mode.value == WindowMode::Borderless {
        return Some("Uses monitor size");
    }
    if id != SettingId::AntiAliasing {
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
        SettingId::FoliageDensity => patch.foliage_density.is_some(),
        SettingId::Upscaling => patch.upscaling.is_some(),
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
            dlss: self.scene_capabilities.dlss && args.can_request_upscaling(),
            fsr: self.scene_capabilities.fsr && args.can_request_upscaling(),
            ..self.scene_capabilities
        }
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
                SettingId::FoliageDensity => self.draft.foliage_density = None,
                SettingId::Upscaling => self.draft.upscaling = None,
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
            SettingId::FoliageDensity => {
                self.draft.foliage_density = next(
                    self.draft.foliage_density,
                    &[FoliageDensityMode::Full, FoliageDensityMode::Authored],
                );
            }
            SettingId::Upscaling => {
                let choices: &[Upscaling] = match (caps.dlss, caps.fsr) {
                    (true, true) => &[
                        Upscaling::DlssQuality,
                        Upscaling::FsrQuality,
                        Upscaling::Off,
                    ],
                    (true, false) => &[Upscaling::DlssQuality, Upscaling::Off],
                    (false, true) => &[Upscaling::FsrQuality, Upscaling::Off],
                    (false, false) => &[Upscaling::Off],
                };
                self.draft.upscaling = next(self.draft.upscaling, choices);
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
        let mut detail = "Select a setting to change its value";
        for &(widget, action) in &self.widgets {
            if let Some(id) = setting(action) {
                let metadata = id.metadata();
                menu.set_hidden(widget, metadata.category != self.category)?;
                let reason = unavailable(id, args, &values, caps);
                menu.set_disabled(widget, reason.is_some())?;
                let mut value = value_text(id, values);
                if id == SettingId::AntiAliasing && values.anti_aliasing.value != self.effective_aa
                {
                    value.push_str(&format!(
                        " / {} active",
                        self.effective_aa.as_str().to_ascii_uppercase()
                    ));
                }
                if id == SettingId::Upscaling && values.upscaling.value != self.effective_upscaling
                {
                    value.push_str(&format!(" / {} active", self.effective_upscaling.label()));
                }
                let title = metadata.label;
                let label = if let Some(reason) = reason {
                    if overridden(id, &args.launch_settings) {
                        format!("{title}: {value} ({reason})")
                    } else {
                        format!("{title}: {reason}")
                    }
                } else if !overridden(id, &self.draft) {
                    format!("{title}: {value} (default)")
                } else {
                    format!("{title}: {value}")
                };
                menu.set_label(widget, label)?;
                if menu.ui().focus() == Some(widget) {
                    detail = reason.unwrap_or(metadata.help);
                }
            } else if action == KEEP {
                menu.set_disabled(
                    widget,
                    !self
                        .pending
                        .as_ref()
                        .is_some_and(|trial| trial.presented.is_some()),
                )?;
            } else if action == APPLY {
                menu.set_disabled(widget, self.draft == args.user_settings)?;
            } else if action == DISPLAY || action == GRAPHICS {
                let active = (action == DISPLAY) == (self.category == Category::Display);
                let name = if action == DISPLAY {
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
        SettingId::FoliageDensity => values.foliage_density.value.label().into(),
        SettingId::Upscaling => values.upscaling.value.label().into(),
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
