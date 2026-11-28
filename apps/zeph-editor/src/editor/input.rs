use anyhow::{Context as _, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_input::{Action, ActionMap, Binding, Context, Control, Event, InputFrame, Router};
use zeph_render::{SceneRenderer, editing::EditCommand};
use zeph_ui::menu::Menu;

use super::Editor;

mod capture;
mod map_editor;
mod presets;

pub(super) use map_editor::MapEditor;
pub(super) use presets::InputPreset;

#[derive(Clone, Copy)]
pub(super) enum Rebind {
    Replace { index: usize, previous: Binding },
    Add { action: Action, context: Context },
}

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
            capture: capture::Capture::default(),
            last_tick: None,
        })
    }

    pub fn advance(&mut self, scene: &mut SceneRenderer) -> Result<InputFrame> {
        let frame = self.router.next_tick();
        scene.apply_action_input(frame)?;
        self.last_tick = Some(frame);
        Ok(frame)
    }

    pub fn reset_after_restore(&mut self) {
        self.router.clear();
        self.capture.reset_devices();
        self.last_tick = None;
    }

    pub fn update_menu(&mut self, menu: &mut Menu) -> Result<(bool, bool)> {
        let paused = menu.is_paused();
        let paint = menu.ui().paint_revision();
        menu.route_actions(&mut self.router)?;
        if menu.captures_gameplay() {
            self.capture.cancel_gameplay_touch(&mut self.router);
        }
        Ok((
            paused || menu.is_paused(),
            paint != menu.ui().paint_revision(),
        ))
    }

    pub fn sync_menu(&mut self, menu: &Menu) -> Result<()> {
        if menu.captures_gameplay() {
            self.capture.cancel_gameplay_touch(&mut self.router);
        }
        menu.sync_router(&mut self.router)
    }

    pub fn sample(
        &mut self,
        response: &egui::Response,
        scene: &mut SceneRenderer,
        dimensions: [f32; 2],
    ) -> Result<(bool, bool)> {
        self.capture.sample(
            &mut self.router,
            response,
            capture::MenuTarget::Scene(scene),
            dimensions,
        )
    }
}

impl Editor {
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

    pub(super) fn show_rebind_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some((owner, binding)) = self.input_binding else {
            return false;
        };
        if owner != ctx.viewport_id() {
            return false;
        }
        let (action, context, heading) = match binding {
            Rebind::Replace { previous, .. } => {
                (previous.action, previous.context, "Rebind keyboard action")
            }
            Rebind::Add { action, context } => (action, context, "Add keyboard binding"),
        };
        let modal = egui::Modal::new(egui::Id::new("game-input-rebind")).show(ctx, |ui| {
            ui.heading(heading);
            ui.label(format!("{context:?}, {action:?}"));
            ui.label("Press a key or chord");
            let (bind_escape, cancel) = ui
                .horizontal(|ui| {
                    (
                        ui.button("Bind Escape").clicked(),
                        ui.button("Cancel").clicked(),
                    )
                })
                .inner;
            if cancel {
                ui.close();
                return None;
            }
            if bind_escape {
                return Some((zeph_input::Key::Escape, zeph_input::Modifiers::default()));
            }
            ui.input(|input| {
                input.events.iter().find_map(|event| match *event {
                    egui::Event::Key {
                        key,
                        physical_key,
                        modifiers,
                        pressed: true,
                        repeat: false,
                    } if key != egui::Key::Escape || modifiers != egui::Modifiers::NONE => {
                        capture::game_key(physical_key.unwrap_or(key))
                            .map(|code| (code, capture::modifiers(modifiers)))
                    }
                    _ => None,
                })
            })
        });
        if let Some((key, modifiers)) = modal.inner {
            self.input_binding = None;
            if let Err(error) = self.apply_rebind(binding, key, modifiers) {
                self.error = Some(format!("Rebind: {error:#}"));
            }
        } else if modal.should_close() {
            self.input_binding = None;
        }
        true
    }

    pub(super) fn cancel_rebind_in(&mut self, viewport: egui::ViewportId) {
        if self
            .input_binding
            .is_some_and(|(owner, _)| owner == viewport)
        {
            self.input_binding = None;
        }
    }

    fn apply_rebind(
        &mut self,
        binding: Rebind,
        key: zeph_input::Key,
        modifiers: zeph_input::Modifiers,
    ) -> Result<()> {
        let mut map = self.session.project().input_map().clone();
        match binding {
            Rebind::Replace { index, previous } => {
                let row = map
                    .bindings
                    .get_mut(index)
                    .context("The input map changed")?;
                ensure!(*row == previous, "The input map changed");
                row.control = Control::Keyboard(key);
                row.modifiers = modifiers;
            }
            Rebind::Add { action, context } => map.bindings.push(Binding {
                action,
                context,
                control: Control::Keyboard(key),
                modifiers,
            }),
        }
        self.invoke_action("set_input_map", Some(EditCommand::SetInputMap { map }))
    }

    pub(super) fn apply_input_preset(&mut self, preset: InputPreset) -> Result<()> {
        self.invoke_action(
            "set_input_map",
            Some(EditCommand::SetInputMap { map: preset.map() }),
        )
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

fn chord(key: zeph_input::Key, modifiers: zeph_input::Modifiers) -> String {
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
    name.push_str(&format!("{key:?}"));
    name
}
