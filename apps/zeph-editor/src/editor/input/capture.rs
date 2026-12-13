use anyhow::Result;
use eframe::egui;
use zeph_input::{
    ActionMap, Control, Device, DeviceKind, Gamepads, Key, Modifiers, MouseControl, Router,
};
use zeph_render::SceneRenderer;
use zeph_ui::menu::{Command as MenuCommand, Menu, PointerPhase, TouchScope};
use zeph_ui::{MAX_ENTRY_BYTES, TextEdit, TextMotion, entry_char, entry_prefix};

const TOUCH: Device = Device {
    kind: DeviceKind::Touch,
    id: 0,
};
mod mouse;
pub(super) mod touch;

pub(in crate::editor) use mouse::MouseUse;
pub(super) use mouse::mouse_button;
use mouse::{MouseCapture, route_wheel_bindings};
use touch::{GameplayTouch, TouchEvent, emulated_pointer, has_touch, window_focused};

#[derive(Default)]
pub(super) struct Capture {
    view: Option<(egui::Id, egui::Rect)>,
    composing: bool,
    ime_owner: bool,
    touch: GameplayTouch,
    mouse: MouseCapture,
    mapped_vertical_wheel: bool,
    gamepads: Gamepads,
    step_prefix_presses: Option<(u64, Vec<egui::Key>)>,
    #[cfg(test)]
    pub(super) use_synthetic_input: bool,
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
    pub fn new(map: &ActionMap) -> Self {
        Self {
            mapped_vertical_wheel: map.bindings.iter().any(|binding| {
                matches!(
                    binding.control,
                    Control::Mouse(MouseControl::WheelUp | MouseControl::WheelDown)
                )
            }),
            ..Self::default()
        }
    }

    pub fn release(&mut self, router: &mut Router) -> bool {
        if self.view.take().is_none() {
            return false;
        }
        self.ime_owner = false;
        router.clear_keyboards();
        router.clear_mouse();
        router.clear_device(TOUCH);
        for id in 0..4 {
            router.clear_device(Device {
                kind: DeviceKind::Gamepad,
                id,
            });
        }
        self.touch = GameplayTouch::default();
        self.gamepads.reset();
        true
    }

    pub fn reset_devices(&mut self) {
        self.touch = GameplayTouch::default();
        self.mouse = MouseCapture::default();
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
            input.events.iter().any(|event| {
                matches!(event,
                    egui::Event::Key { key: egui::Key::F1, pressed: true, modifiers, .. }
                        if modifiers.matches_exact(egui::Modifiers::SHIFT)
                )
            })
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
                window_focused(input)
                    && !input
                        .events
                        .iter()
                        .enumerate()
                        .any(|(index, event)| match event {
                            egui::Event::PointerButton {
                                pos, pressed: true, ..
                            } if !emulated_pointer(&input.events, index) => !rect.contains(*pos),
                            egui::Event::Ime(_) => !self.ime_owner,
                            _ => false,
                        })
            })
    }

    pub fn can_sample_step_prefix(&self, ctx: &egui::Context) -> bool {
        self.is_current(ctx) && !Self::escape_capture(ctx)
    }

    pub fn sample_step_prefix(
        &mut self,
        router: &mut Router,
        ctx: &egui::Context,
        end: usize,
        mods: egui::Modifiers,
    ) -> Result<()> {
        let hovered = self
            .view
            .and_then(|(id, _)| ctx.read_response(id))
            .is_some_and(|response| response.hovered());
        let pass = ctx.cumulative_pass_nr();
        // The fallback view camera also reads logical presses from this batch.
        let (last_pass, presses) = self
            .step_prefix_presses
            .get_or_insert_with(Default::default);
        if *last_pass != pass {
            *last_pass = pass;
            presses.clear();
        }
        ctx.input_mut(|input| {
            for event in &mut input.events[..end] {
                match event {
                    egui::Event::Key {
                        key,
                        pressed,
                        repeat: false,
                        ..
                    } => {
                        if *pressed {
                            presses.push(*key);
                        }
                        route_keyboard_event(router, event)?;
                    }
                    egui::Event::MouseWheel {
                        delta,
                        modifiers: mods,
                        ..
                    } if hovered => {
                        let axes = MouseControl::wheel(delta.x.into(), delta.y.into());
                        let [vertical, horizontal] =
                            route_wheel_bindings(router, axes, modifiers(*mods))?;
                        if vertical {
                            delta.y = 0.0;
                        }
                        if horizontal {
                            delta.x = 0.0;
                        }
                    }
                    _ => {}
                }
            }
            input
                .events
                .extract_if(..end, |event| {
                    matches!(event, egui::Event::Key { repeat: false, .. })
                })
                .for_each(drop);
            Ok::<_, anyhow::Error>(())
        })?;
        let mods = modifiers(mods);
        router.keyboard_modifiers(mods)?;
        router.mouse_modifiers(mods)
    }

    pub fn key_pressed_before_step(&self, pass: u64, key: egui::Key) -> bool {
        self.step_prefix_presses
            .as_ref()
            .is_some_and(|(sampled_pass, keys)| *sampled_pass == pass && keys.contains(&key))
    }

    pub fn sample(
        &mut self,
        router: &mut Router,
        response: &egui::Response,
        mut target: MenuTarget<'_>,
        dimensions: [f32; 2],
        focus_on_secondary: bool,
    ) -> Result<(bool, MouseUse)> {
        let ctx = &response.ctx;
        let mut mouse_used = MouseUse::default();
        let touch_frame = ctx.input(has_touch);
        if self.mapped_vertical_wheel {
            mouse_used.camera_scroll = Some(0.0);
        }
        if Self::escape_capture(ctx) {
            self.release(router);
            self.mouse.add_held(&mut mouse_used);
            return Ok((false, mouse_used));
        }
        let activation = ctx.input(|input| {
            input
                .events
                .iter()
                .enumerate()
                .position(|(index, event)| match event {
                    egui::Event::Touch {
                        phase: egui::TouchPhase::Start,
                        pos,
                        ..
                    } => pos.is_finite() && response.rect.contains(*pos),
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed: true,
                        modifiers: mods,
                    } if response.rect.contains(*pos)
                        && !emulated_pointer(&input.events, index) =>
                    {
                        (focus_on_secondary && *button == egui::PointerButton::Secondary)
                            || response.hovered()
                                && (*button == egui::PointerButton::Primary
                                    || router
                                        .has_mouse_binding(mouse_button(*button), modifiers(*mods)))
                    }
                    _ => false,
                })
        });
        let start = if self.view.is_none() && !response.has_focus() {
            activation.unwrap_or(0)
        } else {
            0
        };
        let non_pointer_click = !touch_frame
            && response.clicked()
            && !response.clicked_by(egui::PointerButton::Primary);
        if activation.is_some() || focus_on_secondary || non_pointer_click {
            response.request_focus();
        }
        if response.has_focus() {
            self.view = Some((response.id, response.rect));
        }
        if !self.is_current(ctx) {
            self.mouse.add_held(&mut mouse_used);
            if self.release(router)
                && let Some(menu) = target.menu_mut()
            {
                menu.clear_pointers();
                return Ok((true, mouse_used));
            }
            return Ok((false, mouse_used));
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
            menu.sync_router(router)?;
        }
        self.sync_touch_scope(
            router,
            target
                .menu()
                .map_or(TouchScope::Gameplay, Menu::touch_scope),
        );
        let mut gameplay_changed = false;
        let mut copied = None;
        let line_scroll = ctx.options(|options| options.input_options.line_scroll_speed);
        let sampled = ctx.input(|input| {
            for (index, event) in input.events.iter().enumerate().skip(start) {
                let editing_text = target.menu().is_some_and(|menu| menu.ui().editing_text());
                if let Some(menu) = target.menu_mut()
                    && editing_text
                {
                    router.clear_mouse();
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
                    egui::Event::Key { .. } => route_keyboard_event(router, event)?,
                    egui::Event::Touch {
                        device_id,
                        id,
                        phase,
                        pos,
                        ..
                    } => {
                        if self.touch.route(
                            router,
                            target.menu_mut(),
                            TouchEvent {
                                id: (device_id, id),
                                phase,
                                pos,
                            },
                            response.rect,
                            dimensions,
                        )? {
                            mouse_used.consume_button(egui::PointerButton::Primary);
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers: mods,
                    } if !emulated_pointer(&input.events, index) => {
                        let accepted = !editing_text && response.rect.contains(pos);
                        if self
                            .mouse
                            .button(router, button, pressed, modifiers(mods), accepted)?
                        {
                            mouse_used.consume_button(button);
                        } else if button == egui::PointerButton::Primary
                            && let Some(menu) = target.menu_mut()
                        {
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
                    egui::Event::PointerMoved(pos) if !emulated_pointer(&input.events, index) => {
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
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers: mods,
                        ..
                    } if response.hovered() => {
                        let axes = MouseControl::wheel(delta.x.into(), delta.y.into());
                        let [vertical, _] = axes;
                        let mut used = false;
                        if !editing_text {
                            [used, _] = route_wheel_bindings(router, axes, modifiers(mods))?;
                        }
                        if !used
                            && vertical.is_some()
                            && let Some(menu) = target.menu_mut()
                            && let Some(point) = input.pointer.hover_pos()
                            && let Some(position) = menu_position(response.rect, point, dimensions)
                        {
                            let rows = match unit {
                                egui::MouseWheelUnit::Point => -delta.y / 28.0,
                                egui::MouseWheelUnit::Line => -delta.y,
                                egui::MouseWheelUnit::Page => -delta.y * 5.0,
                            };
                            used = menu.command(MenuCommand::Scroll { position, rows })?;
                        }
                        if vertical.is_some() {
                            let points = match unit {
                                egui::MouseWheelUnit::Point => delta.y,
                                egui::MouseWheelUnit::Line => delta.y * line_scroll,
                                egui::MouseWheelUnit::Page => {
                                    delta.y * input.viewport_rect().height()
                                }
                            };
                            mouse_used.camera_wheel(points, used, self.mapped_vertical_wheel);
                        }
                    }
                    _ => {}
                }
                gameplay_changed |= target.dispatch_gameplay_actions()?;
                self.sync_touch_scope(
                    router,
                    target
                        .menu()
                        .map_or(TouchScope::Gameplay, Menu::touch_scope),
                );
            }
            let mods = modifiers(input.modifiers);
            router.keyboard_modifiers(mods)?;
            router.mouse_modifiers(mods)
        });
        if let Some(text) = copied {
            ctx.copy_text(text);
        }
        sampled?;
        self.mouse.add_held(&mut mouse_used);
        self.sample_gamepads(router)?;
        self.ime_owner = target.menu().is_some_and(|menu| menu.ui().text_ime());
        if let Some(menu) = target.menu() {
            if let Some((_, caret)) = menu.ui().text_ime_area() {
                let at = |point: [f32; 2]| {
                    response.rect.min
                        + egui::vec2(
                            point[0] / dimensions[0] * response.rect.width(),
                            point[1] / dimensions[1] * response.rect.height(),
                        )
                };
                let caret = egui::Rect::from_min_max(at(caret.min), at(caret.max));
                ctx.output_mut(|output| {
                    output.ime = Some(egui::output::IMEOutput {
                        // egui-winit forwards rect as the native IME anchor.
                        rect: caret,
                        cursor_rect: caret,
                        should_interrupt_composition: false,
                    });
                });
            }
            return Ok((
                gameplay_changed || before != Some(menu.ui().paint_revision()),
                mouse_used,
            ));
        }
        Ok((gameplay_changed, mouse_used))
    }

    fn sample_gamepads(&mut self, router: &mut Router) -> Result<()> {
        #[cfg(test)]
        if self.use_synthetic_input {
            return Ok(());
        }
        let mut result = Ok(());
        self.gamepads.poll_with_axes(|event| {
            if result.is_ok() {
                result = router.event(event);
            }
        });
        result
    }

    pub fn sync_touch_scope(&mut self, router: &mut Router, scope: TouchScope) {
        self.touch.sync_scope(scope, router);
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
}

fn route_keyboard_event(router: &mut Router, event: &egui::Event) -> Result<()> {
    if let egui::Event::Key {
        key,
        physical_key,
        pressed,
        repeat: false,
        modifiers: mods,
    } = *event
        && let Some(key) = game_key(physical_key.unwrap_or(key))
    {
        router.keyboard_button(key, pressed, modifiers(mods))?;
    }
    Ok(())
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
        Ui::Insert => Key::Insert,
        Ui::Backtick => Key::Backquote,
        Ui::Backslash => Key::Backslash,
        Ui::OpenBracket => Key::BracketLeft,
        Ui::CloseBracket => Key::BracketRight,
        Ui::Comma => Key::Comma,
        Ui::Equals => Key::Equal,
        Ui::IntlBackslash => Key::IntlBackslash,
        Ui::Minus => Key::Minus,
        Ui::Period => Key::Period,
        Ui::Quote => Key::Quote,
        Ui::Semicolon => Key::Semicolon,
        Ui::Slash => Key::Slash,
        Ui::F13 => Key::F13,
        Ui::F14 => Key::F14,
        Ui::F15 => Key::F15,
        Ui::F16 => Key::F16,
        Ui::F17 => Key::F17,
        Ui::F18 => Key::F18,
        Ui::F19 => Key::F19,
        Ui::F20 => Key::F20,
        Ui::F21 => Key::F21,
        Ui::F22 => Key::F22,
        Ui::F23 => Key::F23,
        Ui::F24 => Key::F24,
        Ui::F25 => Key::F25,
        Ui::F26 => Key::F26,
        Ui::F27 => Key::F27,
        Ui::F28 => Key::F28,
        Ui::F29 => Key::F29,
        Ui::F30 => Key::F30,
        Ui::F31 => Key::F31,
        Ui::F32 => Key::F32,
        Ui::F33 => Key::F33,
        Ui::F34 => Key::F34,
        Ui::F35 => Key::F35,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
