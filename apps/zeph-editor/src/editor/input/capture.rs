use anyhow::Result;
use eframe::egui;
use zeph_input::{
    Control, Device, DeviceKind, Event, Gamepads, Key, Modifiers, Router, TouchControl,
};
use zeph_render::SceneRenderer;
use zeph_ui::menu::{Command as MenuCommand, Menu, PointerPhase, touch_pointer_id};
use zeph_ui::{MAX_ENTRY_BYTES, TextEdit, TextMotion, entry_char, entry_prefix};

const TOUCH: Device = Device {
    kind: DeviceKind::Touch,
    id: 0,
};
const TOUCH_DEAD_ZONE: f32 = 24.0;

fn touch_phase(phase: egui::TouchPhase) -> PointerPhase {
    match phase {
        egui::TouchPhase::Start => PointerPhase::Down,
        egui::TouchPhase::Move => PointerPhase::Move,
        egui::TouchPhase::End => PointerPhase::Up,
        egui::TouchPhase::Cancel => PointerPhase::Cancel,
    }
}

#[derive(Default)]
pub(super) struct Capture {
    view: Option<(egui::Id, egui::Rect)>,
    composing: bool,
    ime_owner: bool,
    touch: Option<Touch>,
    gamepads: Gamepads,
    #[cfg(test)]
    use_synthetic_input: bool,
}

struct Touch {
    device: egui::TouchDeviceId,
    id: egui::TouchId,
    origin: egui::Pos2,
    directions: [bool; 4],
}

pub(super) enum MenuTarget<'a> {
    Scene(&'a mut SceneRenderer),
    #[cfg(test)]
    Menu(Option<&'a mut Menu>),
}

impl MenuTarget<'_> {
    fn menu(&self) -> Option<&Menu> {
        match self {
            Self::Scene(scene) => scene.menu(),
            #[cfg(test)]
            Self::Menu(menu) => menu.as_deref(),
        }
    }

    fn menu_mut(&mut self) -> Option<&mut Menu> {
        match self {
            Self::Scene(scene) => scene.menu_mut(),
            #[cfg(test)]
            Self::Menu(menu) => menu.as_deref_mut(),
        }
    }

    fn dispatch_gameplay_actions(&mut self) -> Result<bool> {
        match self {
            Self::Scene(scene) if scene.needs_immediate_ui_dispatch() => {
                scene.dispatch_gameplay_ui_actions()
            }
            _ => Ok(false),
        }
    }
}

impl Capture {
    pub fn release(&mut self, router: &mut Router) -> bool {
        if self.view.take().is_none() {
            return false;
        }
        self.ime_owner = false;
        router.clear_keyboards();
        router.clear_device(TOUCH);
        for id in 0..4 {
            router.clear_device(Device {
                kind: DeviceKind::Gamepad,
                id,
            });
        }
        self.reset_devices();
        true
    }

    pub fn reset_devices(&mut self) {
        self.touch = None;
        self.gamepads.reset();
    }

    pub fn validate(&mut self, router: &mut Router, ctx: &egui::Context, visible: bool) -> bool {
        ctx.input(|input| {
            for event in &input.events {
                match event {
                    egui::Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                        self.composing = !text.is_empty();
                    }
                    egui::Event::Ime(egui::ImeEvent::Commit(_)) => {
                        self.composing = false;
                    }
                    _ => {}
                }
            }
        });
        if Self::escape_capture(ctx)
            && let Some((id, _)) = self.view
        {
            ctx.memory_mut(|memory| memory.surrender_focus(id));
        }
        (!visible || !self.is_current(ctx)) && self.release(router)
    }

    fn escape_capture(ctx: &egui::Context) -> bool {
        ctx.input(|input| {
            input.key_pressed(egui::Key::F1)
                && input.modifiers.matches_exact(egui::Modifiers::SHIFT)
        })
    }

    pub fn is_current(&self, ctx: &egui::Context) -> bool {
        let Some((id, rect)) = self.view else {
            return false;
        };
        (self.ime_owner || !self.composing)
            && !ctx.any_popup_open()
            && !ctx.text_edit_focused()
            && ctx.memory(|memory| memory.has_focus(id))
            && ctx.input(|input| {
                input.focused
                    && !input.events.iter().any(|event| match event {
                        egui::Event::PointerButton {
                            pos, pressed: true, ..
                        } => !rect.contains(*pos),
                        egui::Event::Ime(_) => !self.ime_owner,
                        _ => false,
                    })
            })
    }

    pub fn sample(
        &mut self,
        router: &mut Router,
        response: &egui::Response,
        mut target: MenuTarget<'_>,
        dimensions: [f32; 2],
    ) -> Result<(bool, bool)> {
        let ctx = &response.ctx;
        if Self::escape_capture(ctx) {
            self.release(router);
            return Ok((false, false));
        }
        let started_inside = ctx.input(|input| {
            input.events.iter().any(|event| match event {
                egui::Event::Touch {
                    phase: egui::TouchPhase::Start,
                    pos,
                    ..
                } => response.rect.contains(*pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => response.hovered() && response.rect.contains(*pos),
                _ => false,
            })
        });
        if response.clicked() || started_inside {
            response.request_focus();
        }
        if response.has_focus() {
            self.view = Some((response.id, response.rect));
        }
        if !self.is_current(ctx) {
            if self.release(router)
                && let Some(menu) = target.menu_mut()
            {
                menu.clear_pointers();
                return Ok((true, false));
            }
            return Ok((false, false));
        }
        ctx.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: target.menu().is_some(),
                    tab: target.menu().is_some_and(|menu| menu.ui().editing_text()),
                },
            );
        });
        let before = target.menu().map(|menu| menu.ui().paint_revision());
        if let Some(menu) = target.menu_mut() {
            menu.layout(dimensions, [0.0; 4])?;
        }
        let mut scroll_used = false;
        let mut gameplay_changed = false;
        let mut copied = None;
        let sampled = ctx.input(|input| {
            let touch_frame = input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::Touch { .. }));
            for event in &input.events {
                if let Some(menu) = target.menu_mut()
                    && menu.ui().editing_text()
                {
                    if matches!(event, egui::Event::Copy | egui::Event::Cut) {
                        if let Some(text) = menu.ui().selected_entry_text() {
                            copied = Some(text.to_owned());
                            if matches!(event, egui::Event::Cut) {
                                menu.command(MenuCommand::Text {
                                    edit: TextEdit::Delete,
                                })?;
                            }
                        }
                        continue;
                    }
                    let ime = matches!(event, egui::Event::Ime(_));
                    if (ime || !menu.ui().composing_text())
                        && let Some(edit) = text_edit(event, menu.ui().text_ime())
                    {
                        menu.command(MenuCommand::Text { edit })?;
                        continue;
                    }
                    if matches!(event, egui::Event::Key { pressed: true, .. }) {
                        continue;
                    }
                }
                match *event {
                    egui::Event::Key {
                        key,
                        physical_key,
                        pressed,
                        repeat: false,
                        modifiers: mods,
                    } => {
                        if let Some(key) = game_key(physical_key.unwrap_or(key)) {
                            router.keyboard_button(key, pressed, modifiers(mods))?;
                        }
                    }
                    egui::Event::Touch {
                        device_id,
                        id,
                        phase,
                        pos,
                        ..
                    } => {
                        let handled = if let Some(menu) = target.menu_mut() {
                            Self::route_pointer(
                                menu,
                                router,
                                response.rect,
                                touch_pointer_id(device_id.0, id.0),
                                touch_phase(phase),
                                pos,
                                dimensions,
                            )?
                        } else {
                            false
                        };
                        if !handled {
                            self.touch_event(router, device_id, id, phase, pos, response.rect)?;
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        ..
                    } if !touch_frame => {
                        if let Some(menu) = target.menu_mut() {
                            let phase = if pressed {
                                PointerPhase::Down
                            } else {
                                PointerPhase::Up
                            };
                            Self::route_pointer(
                                menu,
                                router,
                                response.rect,
                                0,
                                phase,
                                pos,
                                dimensions,
                            )?;
                        }
                    }
                    egui::Event::PointerMoved(pos) if !touch_frame => {
                        if let Some(menu) = target.menu_mut() {
                            Self::route_pointer(
                                menu,
                                router,
                                response.rect,
                                0,
                                PointerPhase::Move,
                                pos,
                                dimensions,
                            )?;
                        }
                    }
                    egui::Event::MouseWheel { unit, delta, .. }
                        if response.hovered() && delta.y != 0.0 =>
                    {
                        if let Some(menu) = target.menu_mut()
                            && let Some(point) = input.pointer.hover_pos()
                            && let Some(position) = menu_position(response.rect, point, dimensions)
                        {
                            let rows = match unit {
                                egui::MouseWheelUnit::Point => -delta.y / 28.0,
                                egui::MouseWheelUnit::Line => -delta.y,
                                egui::MouseWheelUnit::Page => -delta.y * 5.0,
                            };
                            scroll_used |= menu.command(MenuCommand::Scroll { position, rows })?;
                        }
                    }
                    _ => {}
                }
                gameplay_changed |= target.dispatch_gameplay_actions()?;
            }
            router.keyboard_modifiers(modifiers(input.modifiers))
        });
        if let Some(text) = copied {
            ctx.copy_text(text);
        }
        sampled?;
        self.sample_gamepads(router)?;
        self.ime_owner = target.menu().is_some_and(|menu| menu.ui().text_ime());
        if let Some(menu) = target.menu() {
            if let Some((field, caret)) = menu.ui().text_ime_area() {
                let at = |point: [f32; 2]| {
                    response.rect.min
                        + egui::vec2(
                            point[0] / dimensions[0] * response.rect.width(),
                            point[1] / dimensions[1] * response.rect.height(),
                        )
                };
                ctx.output_mut(|output| {
                    output.ime = Some(egui::output::IMEOutput {
                        rect: egui::Rect::from_min_max(at(field.min), at(field.max)),
                        cursor_rect: egui::Rect::from_min_max(at(caret.min), at(caret.max)),
                        should_interrupt_composition: false,
                    });
                });
            }
            if menu.captures_gameplay() {
                self.cancel_gameplay_touch(router);
            }
            return Ok((
                gameplay_changed || before != Some(menu.ui().paint_revision()),
                scroll_used,
            ));
        }
        Ok((false, false))
    }

    fn sample_gamepads(&mut self, router: &mut Router) -> Result<()> {
        #[cfg(test)]
        if self.use_synthetic_input {
            return Ok(());
        }
        let mut result = Ok(());
        self.gamepads.poll(|event| {
            if result.is_ok() {
                result = router.event(event);
            }
        });
        result
    }

    pub fn cancel_gameplay_touch(&mut self, router: &mut Router) {
        if self.touch.take().is_some() {
            router.clear_device(TOUCH);
        }
    }

    fn route_pointer(
        menu: &mut Menu,
        router: &mut Router,
        rect: egui::Rect,
        id: u64,
        phase: PointerPhase,
        screen: egui::Pos2,
        dimensions: [f32; 2],
    ) -> Result<bool> {
        let Some(position) = menu_position(rect, screen, dimensions) else {
            return Ok(false);
        };
        let handled = menu.command(MenuCommand::Pointer {
            id,
            phase,
            position,
        })?;
        menu.sync_router(router)?;
        Ok(handled)
    }

    fn touch_event(
        &mut self,
        router: &mut Router,
        device: egui::TouchDeviceId,
        id: egui::TouchId,
        phase: egui::TouchPhase,
        position: egui::Pos2,
        rect: egui::Rect,
    ) -> Result<()> {
        if self.touch.is_none() && phase == egui::TouchPhase::Start && rect.contains(position) {
            self.touch = Some(Touch {
                device,
                id,
                origin: position,
                directions: [false; 4],
            });
        }
        let Some(touch) = self
            .touch
            .as_mut()
            .filter(|touch| (touch.device, touch.id) == (device, id))
        else {
            return Ok(());
        };
        let ended = matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel);
        let delta = position - touch.origin;
        let directions = if ended {
            [false; 4]
        } else {
            [-delta.x, delta.x, -delta.y, delta.y].map(|distance| distance > TOUCH_DEAD_ZONE)
        };
        for (index, control) in [
            TouchControl::Left,
            TouchControl::Right,
            TouchControl::Up,
            TouchControl::Down,
        ]
        .into_iter()
        .enumerate()
        {
            if touch.directions[index] != directions[index] {
                router.event(Event::Button {
                    device: TOUCH,
                    control: Control::Touch(control),
                    pressed: directions[index],
                    modifiers: Modifiers::default(),
                })?;
            }
        }
        touch.directions = directions;
        if ended {
            self.touch = None;
        }
        Ok(())
    }
}

fn text_edit(event: &egui::Event, unicode: bool) -> Option<TextEdit> {
    let bounded = |text: &str| entry_prefix(text, MAX_ENTRY_BYTES).to_owned();
    let (key, mods) = match event {
        egui::Event::Text(text) | egui::Event::Paste(text) => {
            return TextEdit::from_text_input(text, unicode);
        }
        egui::Event::Ime(egui::ImeEvent::Preedit {
            text,
            active_range_chars,
        }) if unicode && text.chars().all(entry_char) => {
            let text = bounded(text);
            let cursor = active_range_chars.as_ref().map(|range| {
                let byte = |index| {
                    text.char_indices()
                        .nth(index)
                        .map_or(text.len(), |(byte, _)| byte)
                };
                [byte(range.start), byte(range.end)]
            });
            return Some(TextEdit::Preedit { text, cursor });
        }
        egui::Event::Ime(egui::ImeEvent::Commit(text))
            if unicode && text.chars().all(entry_char) =>
        {
            return Some(TextEdit::ImeCommit {
                text: bounded(text),
            });
        }
        egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => (*key, *modifiers),
        _ => return None,
    };
    let motion = match key {
        egui::Key::ArrowLeft => TextMotion::Left,
        egui::Key::ArrowRight => TextMotion::Right,
        egui::Key::Home => TextMotion::Start,
        egui::Key::End => TextMotion::End,
        egui::Key::Backspace => return Some(TextEdit::Backspace),
        egui::Key::Delete => return Some(TextEdit::Delete),
        egui::Key::Enter => return Some(TextEdit::Commit),
        egui::Key::Escape => return Some(TextEdit::Cancel),
        egui::Key::Tab => {
            return Some(TextEdit::Next {
                backwards: mods.shift,
            });
        }
        egui::Key::A if mods.command => return Some(TextEdit::SelectAll),
        _ => return None,
    };
    Some(TextEdit::Move {
        motion,
        extend: mods.shift,
    })
}

pub(super) fn modifiers(value: egui::Modifiers) -> Modifiers {
    Modifiers {
        shift: value.shift,
        control: value.ctrl,
        alt: value.alt,
        logo: value.mac_cmd,
    }
}

fn menu_position(rect: egui::Rect, screen: egui::Pos2, dimensions: [f32; 2]) -> Option<[f32; 2]> {
    let relative = screen - rect.min;
    rect.is_positive().then(|| {
        [
            relative.x * dimensions[0] / rect.width(),
            relative.y * dimensions[1] / rect.height(),
        ]
    })
}

pub(super) fn game_key(key: egui::Key) -> Option<Key> {
    use egui::Key as Ui;
    Some(match key {
        Ui::A => Key::A,
        Ui::B => Key::B,
        Ui::C => Key::C,
        Ui::D => Key::D,
        Ui::E => Key::E,
        Ui::F => Key::F,
        Ui::G => Key::G,
        Ui::H => Key::H,
        Ui::I => Key::I,
        Ui::J => Key::J,
        Ui::K => Key::K,
        Ui::L => Key::L,
        Ui::M => Key::M,
        Ui::N => Key::N,
        Ui::O => Key::O,
        Ui::P => Key::P,
        Ui::Q => Key::Q,
        Ui::R => Key::R,
        Ui::S => Key::S,
        Ui::T => Key::T,
        Ui::U => Key::U,
        Ui::V => Key::V,
        Ui::W => Key::W,
        Ui::X => Key::X,
        Ui::Y => Key::Y,
        Ui::Z => Key::Z,
        Ui::Num0 => Key::Digit0,
        Ui::Num1 => Key::Digit1,
        Ui::Num2 => Key::Digit2,
        Ui::Num3 => Key::Digit3,
        Ui::Num4 => Key::Digit4,
        Ui::Num5 => Key::Digit5,
        Ui::Num6 => Key::Digit6,
        Ui::Num7 => Key::Digit7,
        Ui::Num8 => Key::Digit8,
        Ui::Num9 => Key::Digit9,
        Ui::ArrowLeft => Key::ArrowLeft,
        Ui::ArrowRight => Key::ArrowRight,
        Ui::ArrowUp => Key::ArrowUp,
        Ui::ArrowDown => Key::ArrowDown,
        Ui::Space => Key::Space,
        Ui::Enter => Key::Enter,
        Ui::Escape => Key::Escape,
        Ui::Tab => Key::Tab,
        Ui::Backspace => Key::Backspace,
        Ui::Delete => Key::Delete,
        Ui::Home => Key::Home,
        Ui::End => Key::End,
        Ui::PageUp => Key::PageUp,
        Ui::PageDown => Key::PageDown,
        Ui::F1 => Key::F1,
        Ui::F2 => Key::F2,
        Ui::F3 => Key::F3,
        Ui::F4 => Key::F4,
        Ui::F5 => Key::F5,
        Ui::F6 => Key::F6,
        Ui::F7 => Key::F7,
        Ui::F8 => Key::F8,
        Ui::F9 => Key::F9,
        Ui::F10 => Key::F10,
        Ui::F11 => Key::F11,
        Ui::F12 => Key::F12,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
