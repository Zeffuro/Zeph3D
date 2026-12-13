use anyhow::{Context as _, Result};
use eframe::egui;
use serde_json::{Value, json};
use zeph_input::{ActionMap, Context, Event, InputFrame, Router};
use zeph_render::{SceneRenderer, editing::EditCommand};
use zeph_ui::menu::Menu;

use super::Editor;

mod capture;
mod map_editor;
mod presets;
mod rebind;

pub(super) use capture::touch::{pointer_left_window, window_focused};
pub(super) use map_editor::MapEditor;
pub(super) use presets::InputPreset;
pub(super) use rebind::Rebind;

pub(super) struct RuntimeInput {
    router: Router,
    capture: capture::Capture,
    last_tick: Option<InputFrame>,
}

impl RuntimeInput {
    pub fn new(map: &ActionMap, local_duel: bool) -> Result<Self> {
        Ok(Self {
            router: if local_duel {
                Router::for_local_duel(map)?
            } else {
                Router::new(map)?
            },
            capture: capture::Capture::new(map),
            last_tick: None,
        })
    }

    pub fn advance(&mut self, scene: &mut SceneRenderer) -> Result<InputFrame> {
        let frame = self.router.next_tick();
        scene.apply_action_input(&frame)?;
        self.last_tick = Some(frame.clone());
        Ok(frame)
    }

    pub fn claims_key(&self, key: egui::Key, modifiers: egui::Modifiers) -> bool {
        capture::game_key(key).is_some_and(|key| {
            self.router
                .keyboard_binding(key, capture::modifiers(modifiers))
                .is_some()
        })
    }

    pub fn can_sample_step_prefix(&self, ctx: &egui::Context) -> bool {
        self.capture.can_sample_step_prefix(ctx)
    }

    pub fn sample_step_prefix(
        &mut self,
        ctx: &egui::Context,
        end: usize,
        modifiers: egui::Modifiers,
    ) -> Result<()> {
        self.capture
            .sample_step_prefix(&mut self.router, ctx, end, modifiers)
    }

    pub fn key_pressed_before_step(&self, pass: u64, key: egui::Key) -> bool {
        self.capture.key_pressed_before_step(pass, key)
    }

    pub fn reset_after_restore(&mut self) {
        self.router.clear();
        self.capture.reset_devices();
        self.last_tick = None;
    }

    pub fn update_menu(&mut self, menu: &mut Menu) -> Result<(bool, bool)> {
        let paused = menu.is_paused();
        let paint = menu.ui().paint_revision();
        self.capture
            .sync_touch_scope(&mut self.router, menu.touch_scope());
        menu.route_actions(&mut self.router)?;
        self.capture
            .sync_touch_scope(&mut self.router, menu.touch_scope());
        Ok((
            paused || menu.is_paused(),
            paint != menu.ui().paint_revision(),
        ))
    }

    pub fn sync_menu(&mut self, menu: &Menu) -> Result<()> {
        self.capture
            .sync_touch_scope(&mut self.router, menu.touch_scope());
        menu.sync_router(&mut self.router)
    }

    pub fn sample(
        &mut self,
        response: &egui::Response,
        scene: &mut SceneRenderer,
        dimensions: [f32; 2],
        focus_on_secondary: bool,
    ) -> Result<(bool, capture::MouseUse)> {
        self.capture.sample(
            &mut self.router,
            response,
            capture::MenuTarget::Scene(scene),
            dimensions,
            focus_on_secondary,
        )
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn use_synthetic_game_input(&mut self) {
        if let Some(input) = self.runtime_input() {
            input.capture.use_synthetic_input = true;
        }
    }

    fn runtime_input(&mut self) -> Option<&mut RuntimeInput> {
        self.play.session.as_mut()?.input.as_mut()
    }

    pub(super) fn game_input_event(&mut self, event: Event) -> Result<()> {
        self.runtime_input()
            .context("Start Play in a scene with action input")?
            .router
            .event(event)
    }

    pub(super) fn inspect_game_input(&self) -> Value {
        let runtime = self
            .play
            .session
            .as_ref()
            .and_then(|session| session.input.as_ref());
        json!({
            "map": self.session.project().input_map(),
            "available": runtime.is_some(),
            "pending": runtime.map(|input| input.router.pending()),
            "last_tick": runtime.and_then(|input| input.last_tick.as_ref()),
            "tick": self.play.session.as_ref().filter(|session| session.input.is_some()).map(|session| session.tick),
        })
    }

    pub(super) fn validate_game_input_capture(&mut self, ctx: &egui::Context, visible: bool) {
        if (!visible || !ctx.input(super::viewport::viewport_input_available))
            && let Some(session) = self.play.session.as_mut()
        {
            session.release_view_focus();
        }
        if let Some(session) = self.play.session.as_mut()
            && session.renderer.uses_visual_pointer()
            && (!visible || !ctx.input(|input| input.focused))
        {
            self.preview_pending |= session
                .renderer
                .update_visual_pointer(session.extent(), None);
        }
        if let Some(session) = self.play.session.as_mut()
            && let Some(input) = session.input.as_mut()
            && input.capture.validate(&mut input.router, ctx, visible)
            && let Some(menu) = session.renderer.menu_mut()
        {
            menu.clear_pointers();
            self.preview_pending = true;
        }
    }

    pub(super) fn release_game_input(&mut self) {
        if let Some(session) = self.play.session.as_mut() {
            session.release_view_focus();
            self.preview_pending |= session
                .renderer
                .update_visual_pointer(session.extent(), None);
            if let Some(input) = session.input.as_mut() {
                input.capture.release(&mut input.router);
            }
            if let Some(menu) = session.renderer.menu_mut() {
                menu.clear_pointers();
            }
        }
    }

    pub(super) fn game_input_captured(&self, ctx: &egui::Context) -> bool {
        self.play
            .session
            .as_ref()
            .and_then(|session| session.input.as_ref())
            .is_some_and(|input| input.capture.is_current(ctx))
    }

    pub(super) fn input_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            self.recording_panel(ui);
            let menu = self
                .play
                .session
                .as_ref()
                .and_then(|session| session.renderer.menu())
                .is_some();
            if let Some(runtime) = self.runtime_input() {
                let pending = runtime.router.pending();
                let mut context = pending.context;
                if menu {
                    ui.label(format!("{context:?}"));
                } else {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut context, Context::Gameplay, "Gameplay");
                        ui.selectable_value(&mut context, Context::Menu, "Menu");
                    });
                }
                if context != pending.context
                    && let Err(error) = runtime.router.event(Event::SetContext { context })
                {
                    self.error = Some(format!("Game input: {error:#}"));
                }
                for (index, actions) in pending.players.iter().enumerate() {
                    let [x, z] = actions.movement();
                    if x != 0.0 || z != 0.0 {
                        ui.label(format!("Player {}, X {x:+.0}, Z {z:+.0}", index + 1));
                    }
                    let [yaw, pitch, zoom] = actions.camera();
                    if [yaw, pitch, zoom] != [0.0; 3] {
                        ui.label(format!(
                            "Player {} camera, Orbit {yaw:+.0}, {pitch:+.0}, Zoom {zoom:+.0}",
                            index + 1
                        ));
                    }
                }
                if let Some(session) = self.play.session.as_ref() {
                    if let Some([x, z]) = session.renderer.input_position() {
                        ui.label(format!("Position, X {x:.2}, Z {z:.2}"));
                    }
                    if session.renderer.has_duel() {
                        duel_input_history(ui, &session.renderer);
                    }
                }
                ui.separator();
            }
            self.input_map_authoring(ui);
        });
    }

    pub(super) fn apply_input_preset(&mut self, preset: InputPreset) -> Result<()> {
        let map = preset.map(self.session.project().input_map());
        self.invoke_action("set_input_map", Some(EditCommand::SetInputMap { map }))
    }
}

fn duel_input_history(ui: &mut egui::Ui, renderer: &SceneRenderer) {
    ui.collapsing("Duel input history", |ui| {
        egui::Grid::new("duel-input-history")
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Tick");
                ui.strong("Player 1");
                ui.strong("Player 2");
                ui.end_row();
                for frame in renderer.duel_history().rev().take(12) {
                    ui.label(frame.tick.to_string());
                    for player in frame.inputs {
                        let actions = [
                            (player.left, "Left"),
                            (player.right, "Right"),
                            (player.attack_pressed, "Strike"),
                        ];
                        ui.horizontal(|ui| {
                            if actions.iter().all(|(active, _)| !active) {
                                ui.label("Idle");
                            }
                            for (_, label) in actions.into_iter().filter(|(active, _)| *active) {
                                ui.label(label);
                            }
                        });
                    }
                    if frame.reset {
                        ui.label("Restart");
                    }
                    ui.end_row();
                }
            });
    });
}

fn chord(control: &str, modifiers: zeph_input::Modifiers) -> String {
    let mut name = String::new();
    for (enabled, label) in [
        (modifiers.control, "Ctrl+"),
        (modifiers.alt, "Alt+"),
        (modifiers.shift, "Shift+"),
        (modifiers.logo, "Command+"),
    ] {
        if enabled {
            name.push_str(label);
        }
    }
    name.push_str(control);
    name
}
