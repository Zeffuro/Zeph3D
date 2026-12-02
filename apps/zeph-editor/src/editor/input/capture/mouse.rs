use anyhow::Result;
use eframe::egui;
use zeph_input::{Modifiers, MouseControl, Router};

#[derive(Default)]
pub(in crate::editor) struct MouseUse {
    buttons: [bool; egui::NUM_POINTER_BUTTONS],
    pub camera_scroll: Option<f32>,
}

impl MouseUse {
    pub fn button(&self, button: egui::PointerButton) -> bool {
        self.buttons[button as usize]
    }

    pub(super) fn consume_button(&mut self, button: egui::PointerButton) {
        self.buttons[button as usize] = true;
    }

    pub(super) fn camera_wheel(&mut self, points: f32, used: bool, raw: bool) {
        if raw && !used {
            *self.camera_scroll.get_or_insert(0.0) += points;
        } else if !raw && used {
            self.camera_scroll = Some(0.0);
        }
    }
}

#[derive(Default)]
pub(super) struct MouseCapture {
    buttons: [bool; egui::NUM_POINTER_BUTTONS],
}

impl MouseCapture {
    pub fn add_held(&self, used: &mut MouseUse) {
        for (used, owned) in used.buttons.iter_mut().zip(self.buttons) {
            *used |= owned;
        }
    }

    pub fn button(
        &mut self,
        router: &mut Router,
        button: egui::PointerButton,
        pressed: bool,
        modifiers: Modifiers,
        accept_press: bool,
    ) -> Result<bool> {
        let control = mouse_button(button);
        let owned = &mut self.buttons[button as usize];
        if pressed {
            *owned = accept_press && router.has_mouse_binding(control, modifiers);
        }
        if *owned {
            router.mouse_button(control, pressed, modifiers)?;
            *owned = pressed;
            return Ok(true);
        }
        Ok(false)
    }
}

pub(super) fn route_wheel_bindings(
    router: &mut Router,
    axes: [Option<MouseControl>; 2],
    modifiers: Modifiers,
) -> Result<[bool; 2]> {
    let mut consumed = [false; 2];
    for (used, control) in consumed.iter_mut().zip(axes) {
        if let Some(control) = control
            && router.has_mouse_binding(control, modifiers)
        {
            router.mouse_wheel(control, modifiers)?;
            *used = true;
        }
    }
    Ok(consumed)
}

pub(in crate::editor::input) fn mouse_button(button: egui::PointerButton) -> MouseControl {
    match button {
        egui::PointerButton::Primary => MouseControl::Left,
        egui::PointerButton::Secondary => MouseControl::Right,
        egui::PointerButton::Middle => MouseControl::Middle,
        egui::PointerButton::Extra1 => MouseControl::Back,
        egui::PointerButton::Extra2 => MouseControl::Forward,
    }
}
