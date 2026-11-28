use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use winit::{
    dpi::{LogicalSize, PhysicalSize},
    window::{Fullscreen, Window},
};
use zeph_asset::AssetId;
use zeph_render::{
    PlayerSettingsLabels, Project, SceneRenderer,
    settings::{
        Capabilities, Category, ResolvedSettings, SettingsPatch, SettingsUiAction, VSync,
        WindowMode,
    },
};
use zeph_rhi::Extent;
use zeph_ui::{Intent, Layer, Widget, WidgetId, menu::Menu};

use crate::{args::Args, preferences};

mod graphics;
mod widgets;

const CONFIRM_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct Screen {
    labels: PlayerSettingsLabels,
    widgets: Vec<(WidgetId, SettingsUiAction)>,
    scene_capabilities: Capabilities,
    category: Category,
    draft: SettingsPatch,
    graphics: graphics::State,
    availability: Option<graphics::Availability>,
    msaa4x: Option<(PhysicalSize<u32>, bool)>,
    status: String,
    pending: Option<Trial>,
}

struct Trial {
    original_size: PhysicalSize<u32>,
    before: ResolvedSettings,
    after: ResolvedSettings,
    expected_vsync: Option<bool>,
    deadline: Instant,
    presented: Option<Extent>,
}

impl Trial {
    fn matches(&self, extent: Extent, borderless: bool) -> bool {
        extent.has_area()
            && borderless == (self.after.window_mode.value == WindowMode::Borderless)
            && (borderless
                || !window_changed(self.before, self.after)
                || self
                    .after
                    .resolution
                    .value
                    .is_none_or(|resolution| extent == resolution.extent()))
    }

    fn ready(&self, window: &Window) -> bool {
        let size = window.inner_size();
        let extent = Extent {
            width: size.width,
            height: size.height,
        };
        self.presented == Some(extent) && self.matches(extent, window.fullscreen().is_some())
    }
}

impl Screen {
    pub fn for_scene(args: &Args, project: &Project, scene: &mut SceneRenderer) -> Option<Self> {
        if !args.interactive_settings() {
            return None;
        }
        let definition = &project.scenes[scene.scene_index()];
        let labels = definition.player_settings_labels()?;
        let scene_capabilities = Capabilities {
            foliage_density: scene.supports_foliage_density()
                || project
                    .scenes
                    .iter()
                    .any(|scene| Capabilities::for_scene(scene).foliage_density),
            ..Capabilities::for_scene(definition)
        };
        Some(Self::attach(
            scene.menu_mut()?,
            labels,
            args.user_settings,
            scene_capabilities,
        ))
    }

    fn attach(
        menu: &mut Menu,
        labels: PlayerSettingsLabels,
        saved: SettingsPatch,
        scene_capabilities: Capabilities,
    ) -> Self {
        menu.enable_host_actions();
        let widgets = menu
            .ui()
            .document()
            .nodes
            .iter()
            .filter_map(|node| {
                let Widget::Button {
                    intent: Intent::HostAction { id },
                } = &node.kind
                else {
                    return None;
                };
                Some((node.id, SettingsUiAction::from_id(id.as_str())?))
            })
            .collect();
        Self {
            labels,
            widgets,
            scene_capabilities,
            category: Category::Display,
            draft: saved,
            graphics: graphics::State::default(),
            availability: None,
            msaa4x: None,
            status: String::new(),
            pending: None,
        }
    }

    pub fn has_trial(&self) -> bool {
        self.pending.is_some()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|trial| trial.deadline)
    }

    pub fn trial_vsync(&self) -> Option<VSync> {
        self.pending.as_ref().map(|trial| trial.after.vsync.value)
    }

    pub fn mark_presented(&mut self, window: &Window, extent: Extent, vsync_enabled: bool) {
        if let Some(trial) = &mut self.pending {
            let size = window.inner_size();
            trial.presented = (size.width == extent.width
                && size.height == extent.height
                && trial
                    .expected_vsync
                    .is_none_or(|value| value == vsync_enabled)
                && trial.matches(extent, window.fullscreen().is_some()))
            .then_some(extent);
        }
    }

    pub fn expire(
        &mut self,
        scene: &mut SceneRenderer,
        args: &Args,
        window: &Window,
        now: Instant,
    ) {
        if self
            .pending
            .as_ref()
            .is_some_and(|trial| now >= trial.deadline)
        {
            self.rollback(scene, window);
            self.draft = args.user_settings;
            self.status = "Display change timed out".into();
            window.request_redraw();
        }
    }

    pub fn update(
        &mut self,
        actions: &[(Layer, AssetId)],
        args: &mut Args,
        project: &Project,
        scene: &mut SceneRenderer,
        output: &super::Output,
        now: Instant,
    ) -> Result<()> {
        let window = &output.window;
        let renderer = output.renderer.as_ref();
        self.expire(scene, args, window, now);
        let menu = scene
            .menu_mut()
            .context("settings screen has no runtime menu")?;
        let layer = menu.ui().layer();
        let previewing_settings = menu.is_previewing_settings();
        if matches!(layer, Layer::Settings | Layer::Confirm) {
            self.graphics = graphics::State::read(renderer, output.upscaling);
        }
        if layer == Layer::Settings {
            self.availability
                .get_or_insert_with(|| graphics::Availability::detect(args));
            let size = window.inner_size();
            if self.msaa4x.is_none_or(|(checked, _)| checked != size) {
                self.msaa4x = Some((size, renderer.supports_msaa4x()));
            }
        } else {
            self.msaa4x = None;
        }
        if layer != Layer::Confirm && self.has_trial() {
            self.rollback(scene, window);
            self.draft = args.user_settings;
            self.status = "Display settings reverted".into();
        }
        if !matches!(layer, Layer::Settings | Layer::Confirm) && !previewing_settings {
            self.draft = args.user_settings;
            self.status.clear();
        }
        for (origin, id) in actions {
            let Some(action) = SettingsUiAction::from_id(id.as_str()) else {
                continue;
            };
            if *origin != scene.menu().unwrap().ui().layer() || *origin != action.layer() {
                continue;
            }
            if let Err(error) = self.action(action, args, project, scene, window, now) {
                eprintln!("Player settings: {error:#}");
                self.status = error.to_string().chars().take(100).collect();
            }
        }
        self.update_widgets(args, project, scene.menu_mut().unwrap(), now)
    }

    fn action(
        &mut self,
        action: SettingsUiAction,
        args: &mut Args,
        project: &Project,
        scene: &mut SceneRenderer,
        window: &Window,
        now: Instant,
    ) -> Result<()> {
        match action {
            SettingsUiAction::Category(category) => self.category = category,
            SettingsUiAction::ResetCategory => self.reset(args, Some(self.category)),
            SettingsUiAction::ResetAll => self.reset(args, None),
            SettingsUiAction::Apply => {
                if self.draft == args.user_settings {
                    return Ok(());
                }
                let before = args.settings_for_user(project, &args.user_settings);
                let after = args.settings_for_user(project, &self.draft);
                let expected_vsync = (before.vsync.value != after.vsync.value
                    && self.graphics.vsync_off_unavailable().is_none())
                .then_some(after.vsync.value == VSync::On);
                if window_changed(before, after) || expected_vsync.is_some() {
                    scene.menu_mut().unwrap().request_confirmation()?;
                    self.pending = Some(Trial {
                        original_size: window.inner_size(),
                        before,
                        after,
                        expected_vsync,
                        deadline: now + CONFIRM_TIMEOUT,
                        presented: None,
                    });
                    set_display(window, before, after);
                    scene.apply_runtime_effects(after);
                } else {
                    self.commit(args, scene, after)?;
                }
            }
            SettingsUiAction::Keep => {
                let trial = self.pending.as_ref().context("No display change to keep")?;
                ensure!(
                    trial.ready(window),
                    "Waiting for the display mode to present"
                );
                let after = trial.after;
                if let Err(error) = self.commit(args, scene, after) {
                    self.rollback(scene, window);
                    self.draft = args.user_settings;
                    return Err(error);
                }
                self.pending = None;
                scene.menu_mut().unwrap().close_confirmation()?;
            }
            SettingsUiAction::Revert => {
                self.rollback(scene, window);
                self.draft = args.user_settings;
                self.status = "Display settings reverted".into();
            }
            SettingsUiAction::Change(setting) => {
                self.cycle(setting, args, project);
            }
        }
        Ok(())
    }

    fn commit(
        &mut self,
        args: &mut Args,
        scene: &mut SceneRenderer,
        after: ResolvedSettings,
    ) -> Result<()> {
        let path = args
            .player_settings
            .as_deref()
            .context("Preferences file location unavailable")?;
        preferences::save(path, args.user_settings, self.draft)
            .context("Could not save player preferences")?;
        args.user_settings = self.draft;
        args.runtime_settings = Some(after);
        scene.apply_runtime_effects(after);
        self.status = if args.startup_settings().is_some_and(|startup| {
            zeph_render::settings::SettingId::ALL
                .into_iter()
                .any(|id| graphics::needs_relaunch(id, startup, after))
        }) {
            "Saved. Relaunch to apply graphics changes".into()
        } else {
            "Settings saved".into()
        };
        Ok(())
    }

    fn rollback(&mut self, scene: &mut SceneRenderer, window: &Window) {
        if let Some(trial) = self.pending.take() {
            set_display(window, trial.after, trial.before);
            if window_changed(trial.before, trial.after)
                && trial.before.window_mode.value == WindowMode::Windowed
            {
                let _ = window.request_inner_size(trial.original_size);
            }
            scene.apply_runtime_effects(trial.before);
            if let Some(menu) = scene
                .menu_mut()
                .filter(|menu| menu.ui().layer() == Layer::Confirm)
            {
                let _ = menu.close_confirmation();
            }
        }
    }
}

fn window_changed(before: ResolvedSettings, after: ResolvedSettings) -> bool {
    before.window_mode.value != after.window_mode.value
        || (after.window_mode.value == WindowMode::Windowed
            && before.resolution.value != after.resolution.value)
}

fn set_display(window: &Window, before: ResolvedSettings, after: ResolvedSettings) {
    if !window_changed(before, after) {
        return;
    }
    if before.window_mode.value != after.window_mode.value {
        window.set_fullscreen(match after.window_mode.value {
            WindowMode::Windowed => None,
            WindowMode::Borderless => Some(Fullscreen::Borderless(None)),
        });
    }
    if after.window_mode.value == WindowMode::Windowed {
        if let Some(resolution) = after.resolution.value {
            let size = resolution.extent();
            let _ = window.request_inner_size(PhysicalSize::new(size.width, size.height));
        } else if before.resolution.value.is_some() {
            let _ = window.request_inner_size(LogicalSize::new(960.0, 600.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_render::settings::{FrameLimit, Resolution, SettingsLayers};

    #[test]
    fn vsync_only_trial_accepts_a_manually_resized_window() -> Result<()> {
        let patch = SettingsPatch {
            resolution: Some(Resolution::new(960, 600)?),
            ..SettingsPatch::default()
        };
        let resolve = |patch: &SettingsPatch| {
            SettingsLayers {
                user: Some(patch),
                ..SettingsLayers::default()
            }
            .effective()
        };
        let before = resolve(&patch);
        let after = resolve(&SettingsPatch {
            vsync: Some(VSync::Off),
            ..patch
        });
        let size = PhysicalSize::new(1024, 768);
        let trial = Trial {
            original_size: size,
            before,
            after,
            expected_vsync: Some(false),
            deadline: Instant::now() + CONFIRM_TIMEOUT,
            presented: None,
        };
        assert!(!window_changed(before, after));
        assert!(trial.matches(super::super::as_extent(size), false));
        assert!(!trial.matches(super::super::as_extent(size), true));

        let after = resolve(&SettingsPatch {
            frame_limit: Some(FrameLimit::Fps60),
            ..patch
        });
        assert!(!window_changed(before, after));
        Ok(())
    }
}
