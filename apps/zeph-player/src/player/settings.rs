use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use winit::{
    dpi::{LogicalSize, PhysicalSize},
    window::{Fullscreen, Window},
};
use zeph_render::{
    PlayerSettingsLabels, Project, SceneRenderer,
    settings::{Capabilities, Category, ResolvedSettings, SettingsPatch, Upscaling, WindowMode},
};
use zeph_rhi::{AntiAliasing, Extent, Renderer};
use zeph_ui::{Intent, Layer, Widget, WidgetId, menu::Menu};

use crate::{args::Args, preferences};

mod widgets;

const CONFIRM_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct Screen {
    labels: PlayerSettingsLabels,
    widgets: Vec<(WidgetId, u16)>,
    scene_capabilities: Capabilities,
    category: Category,
    draft: SettingsPatch,
    effective_aa: AntiAliasing,
    effective_upscaling: Upscaling,
    msaa4x: Option<(PhysicalSize<u32>, bool)>,
    status: String,
    pending: Option<Trial>,
}

struct Trial {
    original_size: PhysicalSize<u32>,
    before: ResolvedSettings,
    after: ResolvedSettings,
    deadline: Instant,
    presented: Option<Extent>,
}

impl Trial {
    fn matches(&self, extent: Extent, borderless: bool) -> bool {
        extent.has_area()
            && borderless == (self.after.window_mode.value == WindowMode::Borderless)
            && (borderless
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
                } = node.kind
                else {
                    return None;
                };
                Some((node.id, id))
            })
            .collect();
        Self {
            labels,
            widgets,
            scene_capabilities,
            category: Category::Display,
            draft: saved,
            effective_aa: AntiAliasing::Off,
            effective_upscaling: Upscaling::Off,
            msaa4x: None,
            status: String::new(),
            pending: None,
        }
    }

    pub fn set_effective_upscaling(&mut self, mode: Upscaling) {
        self.effective_upscaling = mode;
    }

    pub fn has_trial(&self) -> bool {
        self.pending.is_some()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|trial| trial.deadline)
    }

    pub fn mark_presented(&mut self, window: &Window, extent: Extent) {
        if let Some(trial) = &mut self.pending {
            let size = window.inner_size();
            trial.presented = (size.width == extent.width
                && size.height == extent.height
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
        args: &mut Args,
        project: &Project,
        scene: &mut SceneRenderer,
        window: &Window,
        renderer: &dyn Renderer,
        now: Instant,
    ) -> Result<()> {
        self.expire(scene, args, window, now);
        let menu = scene
            .menu_mut()
            .context("settings screen has no runtime menu")?;
        let layer = menu.ui().layer();
        self.effective_aa = renderer.anti_aliasing();
        if layer == Layer::Settings {
            let size = window.inner_size();
            if self.msaa4x.is_none_or(|(checked, _)| checked != size) {
                self.msaa4x = Some((size, renderer.supports_msaa4x()));
            }
        } else {
            self.msaa4x = None;
        }
        let actions = menu.drain_host_actions();
        if layer != Layer::Confirm && self.has_trial() {
            self.rollback(scene, window);
            self.draft = args.user_settings;
            self.status = "Display settings reverted".into();
        }
        if matches!(layer, Layer::Pause | Layer::Hud) {
            self.draft = args.user_settings;
            self.status.clear();
        }
        for (origin, id) in actions {
            if origin != scene.menu().unwrap().ui().layer() {
                continue;
            }
            if let Err(error) = self.action(origin, id, args, project, scene, window, now) {
                eprintln!("Player settings: {error:#}");
                self.status = error.to_string().chars().take(100).collect();
            }
        }
        self.update_widgets(args, project, scene.menu_mut().unwrap(), now)
    }

    #[allow(clippy::too_many_arguments)]
    fn action(
        &mut self,
        layer: Layer,
        id: u16,
        args: &mut Args,
        project: &Project,
        scene: &mut SceneRenderer,
        window: &Window,
        now: Instant,
    ) -> Result<()> {
        match (layer, id) {
            (Layer::Settings, widgets::DISPLAY) => self.category = Category::Display,
            (Layer::Settings, widgets::GRAPHICS) => self.category = Category::Graphics,
            (Layer::Settings, widgets::RESET_CATEGORY) => self.reset(args, Some(self.category)),
            (Layer::Settings, widgets::RESET_ALL) => self.reset(args, None),
            (Layer::Settings, widgets::APPLY) => {
                if self.draft == args.user_settings {
                    return Ok(());
                }
                let before = args.settings_for_user(project, &args.user_settings);
                let after = args.settings_for_user(project, &self.draft);
                if display_changed(before, after) {
                    scene.menu_mut().unwrap().request_confirmation()?;
                    self.pending = Some(Trial {
                        original_size: window.inner_size(),
                        before,
                        after,
                        deadline: now + CONFIRM_TIMEOUT,
                        presented: None,
                    });
                    set_display(window, before, after);
                    scene.apply_runtime_effects(after);
                } else {
                    self.commit(args, scene, after)?;
                }
            }
            (Layer::Confirm, widgets::KEEP) => {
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
            (Layer::Confirm, widgets::REVERT) => {
                self.rollback(scene, window);
                self.draft = args.user_settings;
                self.status = "Display settings reverted".into();
            }
            (Layer::Settings, id) => {
                let Some(setting) = widgets::setting(id) else {
                    return Ok(());
                };
                self.cycle(setting, args, project);
            }
            _ => {}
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
        self.status = if after.upscaling.value != self.effective_upscaling {
            "Saved. Restart to apply upscaling".into()
        } else if after.anti_aliasing.value != args.graphics.anti_aliasing {
            "Saved. Restart to apply anti-aliasing".into()
        } else {
            "Settings saved".into()
        };
        Ok(())
    }

    fn rollback(&mut self, scene: &mut SceneRenderer, window: &Window) {
        if let Some(trial) = self.pending.take() {
            set_display(window, trial.after, trial.before);
            if trial.before.window_mode.value == WindowMode::Windowed {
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

fn display_changed(before: ResolvedSettings, after: ResolvedSettings) -> bool {
    before.window_mode.value != after.window_mode.value
        || (after.window_mode.value == WindowMode::Windowed
            && before.resolution.value != after.resolution.value)
}

fn set_display(window: &Window, before: ResolvedSettings, after: ResolvedSettings) {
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
