use anyhow::{Context as _, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_input::{ActionMap, Binding, Context, Control, Event, GamepadControl, InputFrame, Router};
use zeph_render::{SceneRenderer, editing::EditCommand};
use zeph_ui::menu::Menu;

use super::Editor;

mod capture;

#[derive(Clone, Copy)]
pub(super) struct Rebind {
    index: usize,
    previous: Binding,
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
        menu: Option<&mut Menu>,
        dimensions: [f32; 2],
    ) -> Result<(bool, bool)> {
        self.capture
            .sample(&mut self.router, response, menu, dimensions)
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
                        ui.label(format!("Player {} · X {x:+.0} · Z {z:+.0}", index + 1));
                    }
                    let [yaw, pitch, zoom] = actions.camera();
                    if [yaw, pitch, zoom] != [0.0; 3] {
                        ui.label(format!(
                            "Player {} camera · Orbit {yaw:+.0}, {pitch:+.0} · Zoom {zoom:+.0}",
                            index + 1
                        ));
                    }
                }
                if let Some(session) = self.play.session.as_ref() {
                    if let Some([x, z]) = session.renderer.input_position() {
                        ui.label(format!("Position · X {x:.2} · Z {z:.2}"));
                    }
                    if session.renderer.has_duel() {
                        duel_input_history(ui, &session.renderer);
                    }
                }
                ui.separator();
            }
            let editable = !self.play.active() && !self.session.has_active_transaction();
            let map = self.session.project().input_map();
            if ui
                .add_enabled(
                    editable && !map.is_default(),
                    egui::Button::new("Restore defaults"),
                )
                .clicked()
            {
                self.execute(EditCommand::SetInputMap {
                    map: ActionMap::default(),
                });
                return;
            }
            for (index, &binding) in map.bindings.iter().enumerate() {
                let Control::Keyboard(key) = binding.control else {
                    continue;
                };
                let response = ui.add_enabled(
                    editable,
                    egui::Button::new(format!(
                        "{:?} · {:?} · {}",
                        binding.context,
                        binding.action,
                        chord(key, binding.modifiers)
                    ))
                    .truncate(),
                );
                if response
                    .on_hover_text("Rebind this keyboard action")
                    .clicked()
                {
                    self.input_binding = Some(Rebind {
                        index,
                        previous: binding,
                    });
                }
            }
            let gamepad = ui
                .collapsing("Gamepad bindings", |ui| {
                    ui.add_enabled_ui(editable, |ui| gamepad_bindings(ui, map))
                        .inner
                })
                .body_returned
                .flatten();
            if let Some((index, replacement)) = gamepad {
                let mut map = map.clone();
                let previous = map.bindings[index];
                let control = Control::Gamepad(replacement);
                if let Some(other) = map
                    .bindings
                    .iter_mut()
                    .find(|other| other.context == previous.context && other.control == control)
                {
                    other.control = previous.control;
                }
                map.bindings[index].control = control;
                self.execute(EditCommand::SetInputMap { map });
            }
        });
    }

    pub(super) fn show_rebind_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some(binding) = self.input_binding else {
            return false;
        };
        let mut candidate = None;
        let modal = egui::Modal::new(egui::Id::new("game-input-rebind")).show(ctx, |ui| {
            ui.heading("Rebind keyboard action");
            ui.label(format!(
                "{:?} · {:?}",
                binding.previous.context, binding.previous.action
            ));
            ui.label("Press a key or chord");
            if ui.button("Cancel").clicked() {
                ui.close();
            } else {
                candidate = ui.input(|input| {
                    input.events.iter().find_map(|event| match *event {
                        egui::Event::Key {
                            key,
                            physical_key,
                            modifiers,
                            pressed: true,
                            repeat: false,
                        } if key != egui::Key::Escape => {
                            capture::game_key(physical_key.unwrap_or(key))
                                .map(|code| (code, capture::modifiers(modifiers)))
                        }
                        _ => None,
                    })
                });
            }
        });
        if modal.should_close() {
            self.input_binding = None;
        } else if let Some((key, modifiers)) = candidate {
            self.input_binding = None;
            if let Err(error) = self.apply_rebind(binding, key, modifiers) {
                self.error = Some(format!("Rebind: {error:#}"));
            }
        }
        true
    }

    fn apply_rebind(
        &mut self,
        binding: Rebind,
        key: zeph_input::Key,
        modifiers: zeph_input::Modifiers,
    ) -> Result<()> {
        let mut map = self.session.project().input_map().clone();
        let row = map
            .bindings
            .get_mut(binding.index)
            .context("The input map changed")?;
        ensure!(*row == binding.previous, "The input map changed");
        row.control = Control::Keyboard(key);
        row.modifiers = modifiers;
        self.invoke_action("set_input_map", Some(EditCommand::SetInputMap { map }))
    }
}

fn gamepad_bindings(ui: &mut egui::Ui, map: &ActionMap) -> Option<(usize, GamepadControl)> {
    for (index, binding) in map.bindings.iter().enumerate() {
        let Control::Gamepad(current) = binding.control else {
            continue;
        };
        let response = ui.horizontal_wrapped(|ui| {
            ui.label(format!("{:?} · {:?}", binding.context, binding.action));
            egui::ComboBox::from_id_salt(("gamepad-binding", index))
                .selected_text(current.label())
                .show_ui(ui, |ui| {
                    for control in GamepadControl::ALL {
                        let conflict = map.bindings.iter().find(|other| {
                            other.context == binding.context
                                && other.control == Control::Gamepad(control)
                                && control != current
                        });
                        let label = match conflict {
                            Some(existing) => {
                                format!("{} · Swap with {:?}", control.label(), existing.action)
                            }
                            None => control.label().into(),
                        };
                        if ui.selectable_label(control == current, label).clicked()
                            && control != current
                        {
                            return Some((index, control));
                        }
                    }
                    None
                })
                .inner
                .flatten()
        });
        if response.inner.is_some() {
            return response.inner;
        }
    }
    None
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
