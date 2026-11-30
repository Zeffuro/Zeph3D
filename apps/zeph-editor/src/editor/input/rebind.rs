use anyhow::{Context as _, Result, ensure};
use eframe::egui;
use zeph_input::{Action, Binding, Context, Control, Key, Modifiers, MouseControl};
use zeph_render::editing::EditCommand;

use super::{
    Editor,
    capture::{
        self,
        touch::{Contact, TouchEvent, Update, emulated_pointer, window_focused},
    },
    map_editor,
};

pub(in crate::editor) struct Rebind {
    target: Target,
    device: Device,
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    Replace { index: usize, previous: Binding },
    Add { action: Action, context: Context },
}

pub(super) enum Device {
    Keyboard,
    Mouse(Option<MouseCapture>),
    Touch(Option<TouchCapture>),
    #[cfg(any(windows, target_os = "linux"))]
    Gamepad(Box<zeph_input::Gamepads>),
}

pub(super) struct MouseCapture {
    pointer: Option<egui::Pos2>,
    opened_frame: u64,
}

pub(super) struct TouchCapture {
    contact: Contact,
    opened_frame: u64,
}

type Chord = (Control, Modifiers);

impl Device {
    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn gamepad() -> Self {
        let mut gamepads = zeph_input::Gamepads::default();
        gamepads.reset();
        Self::Gamepad(Box::new(gamepads))
    }

    fn label(&self) -> &str {
        match self {
            Self::Keyboard => "keyboard",
            Self::Mouse(_) => "mouse",
            Self::Touch(_) => "touch",
            #[cfg(any(windows, target_os = "linux"))]
            Self::Gamepad(_) => "gamepad",
        }
    }

    fn sample(&mut self, ui: &mut egui::Ui) -> Option<Chord> {
        match self {
            Self::Keyboard => {
                ui.label("Press a key or chord");
                ui.input(|input| input.events.iter().find_map(keyboard_chord))
            }
            Self::Mouse(capture) => {
                let area = ui.add_sized(
                    [230.0, 80.0],
                    egui::Button::new("Click or scroll here").sense(egui::Sense::hover()),
                );
                let frame = ui.ctx().cumulative_frame_nr();
                ui.input(|input| {
                    if !input.focused {
                        *capture = None;
                        return None;
                    }
                    let capture = capture.get_or_insert(MouseCapture {
                        pointer: None,
                        opened_frame: frame,
                    });
                    let previous =
                        std::mem::replace(&mut capture.pointer, input.pointer.hover_pos());
                    if frame == capture.opened_frame {
                        return None;
                    }
                    mouse_chord(previous, area.rect, &input.events)
                })
            }
            Self::Touch(capture) => {
                let area = ui.add_sized(
                    [230.0, 80.0],
                    egui::Button::new("Tap or drag here").sense(egui::Sense::hover()),
                );
                let frame = ui.ctx().cumulative_frame_nr();
                let capture = capture.get_or_insert_with(|| TouchCapture {
                    contact: Contact::default(),
                    opened_frame: frame,
                });
                ui.input(|input| {
                    if !window_focused(input) {
                        capture.contact.clear();
                        return None;
                    }
                    if frame == capture.opened_frame {
                        return None;
                    }
                    input
                        .events
                        .iter()
                        .filter_map(TouchEvent::from_egui)
                        .find_map(|event| match capture.contact.sample(event, area.rect) {
                            Some(Update::End(Some(control))) => {
                                Some((Control::Touch(control), Modifiers::default()))
                            }
                            _ => None,
                        })
                })
            }
            #[cfg(any(windows, target_os = "linux"))]
            Self::Gamepad(gamepads) => {
                ui.label("Press a button, squeeze a trigger, or move a stick");
                if !ui.input(|input| input.focused) {
                    gamepads.reset();
                    return None;
                }
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(16));
                let mut candidate = None;
                gamepads.poll(|event| {
                    if let zeph_input::Event::Button {
                        control: Control::Gamepad(control),
                        pressed: true,
                        ..
                    } = event
                    {
                        candidate.get_or_insert((Control::Gamepad(control), Modifiers::default()));
                    }
                });
                candidate
            }
        }
    }
}

impl Rebind {
    pub(super) fn new(target: Target, device: Device) -> Self {
        Self { target, device }
    }
}

impl Editor {
    pub(in crate::editor) fn show_rebind_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some((owner, rebind)) = &mut self.input_binding else {
            return false;
        };
        if *owner != ctx.viewport_id() {
            return false;
        }
        let target = rebind.target;
        let device = rebind.device.label();
        let records_touch = matches!(rebind.device, Device::Touch(_));
        let (action, context, heading) = match target {
            Target::Replace { previous, .. } => (
                previous.action,
                previous.context,
                format!("Rebind {device} action"),
            ),
            Target::Add { action, context } => (action, context, format!("Add {device} binding")),
        };
        let modal = egui::Modal::new(egui::Id::new("game-input-rebind")).show(ctx, |ui| {
            ui.heading(heading);
            ui.label(format!(
                "{context:?}, {}",
                map_editor::action_label(&action)
            ));
            let candidate = rebind.device.sample(ui);
            let (bind_escape, cancel) = ui
                .horizontal(|ui| {
                    (
                        matches!(rebind.device, Device::Keyboard)
                            && ui.button("Bind Escape").clicked(),
                        ui.button("Cancel").clicked(),
                    )
                })
                .inner;
            if cancel {
                ui.close();
                return None;
            }
            if bind_escape {
                return Some((Control::Keyboard(Key::Escape), Modifiers::default()));
            }
            candidate
        });
        if records_touch && modal.should_close() {
            self.input_binding = None;
        } else if let Some(chord) = modal.inner.filter(|_| {
            !modal.backdrop_response.clicked() && (!records_touch || modal.is_top_modal)
        }) {
            self.input_binding = None;
            if let Err(error) = self.apply_rebind(target, chord) {
                let error = format!("Rebind: {error:#}");
                self.input_map_editor.error = Some(error.clone());
                self.error = Some(error);
            }
        } else if !records_touch && modal.should_close() {
            self.input_binding = None;
        }
        true
    }

    pub(in crate::editor) fn cancel_rebind_in(&mut self, viewport: egui::ViewportId) {
        if self
            .input_binding
            .as_ref()
            .is_some_and(|(owner, _)| *owner == viewport)
        {
            self.input_binding = None;
        }
    }

    fn apply_rebind(&mut self, target: Target, (control, modifiers): Chord) -> Result<()> {
        let mut map = self.session.project().input_map().clone();
        match target {
            Target::Replace { index, previous } => {
                let row = map
                    .bindings
                    .get_mut(index)
                    .context("The input map changed")?;
                ensure!(*row == previous, "The input map changed");
                row.control = control;
                row.modifiers = modifiers;
            }
            Target::Add { action, context } => map.bindings.push(Binding {
                action,
                context,
                control,
                modifiers,
            }),
        }
        self.invoke_action("set_input_map", Some(EditCommand::SetInputMap { map }))
    }
}

fn keyboard_chord(event: &egui::Event) -> Option<Chord> {
    match *event {
        egui::Event::Key {
            key,
            physical_key,
            modifiers,
            pressed: true,
            repeat: false,
        } if key != egui::Key::Escape || modifiers != egui::Modifiers::NONE => {
            capture::game_key(physical_key.unwrap_or(key))
                .map(|key| (Control::Keyboard(key), capture::modifiers(modifiers)))
        }
        _ => None,
    }
}

fn mouse_chord(
    mut pointer: Option<egui::Pos2>,
    area: egui::Rect,
    events: &[egui::Event],
) -> Option<Chord> {
    for (index, event) in events.iter().enumerate() {
        if emulated_pointer(events, index) {
            continue;
        }
        match *event {
            egui::Event::PointerMoved(pos) => pointer = Some(pos),
            egui::Event::PointerGone => pointer = None,
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            } => {
                pointer = Some(pos);
                if pressed && area.contains(pos) {
                    return Some((
                        Control::Mouse(capture::mouse_button(button)),
                        capture::modifiers(modifiers),
                    ));
                }
            }
            egui::Event::MouseWheel {
                delta, modifiers, ..
            } if pointer.is_some_and(|pos| area.contains(pos)) => {
                let [vertical, horizontal] = MouseControl::wheel(delta.x.into(), delta.y.into());
                if let Some(control) = vertical.or(horizontal) {
                    return Some((Control::Mouse(control), capture::modifiers(modifiers)));
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_input::TouchControl;

    const AREA: egui::Rect =
        egui::Rect::from_min_max(egui::pos2(10.0, 10.0), egui::pos2(90.0, 90.0));
    const INSIDE: egui::Pos2 = egui::pos2(20.0, 20.0);
    const OUTSIDE: egui::Pos2 = egui::pos2(110.0, 110.0);

    fn click(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::SHIFT,
        }
    }

    fn touch(device: u64, id: u64, phase: egui::TouchPhase, pos: egui::Pos2) -> egui::Event {
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(device),
            id: egui::TouchId(id),
            phase,
            pos,
            force: None,
        }
    }

    fn touch_recorder() -> impl FnMut(bool, Vec<egui::Event>) -> Option<Chord> {
        let ctx = egui::Context::default();
        let mut device = Device::Touch(None);
        move |focused, events| {
            let mut chord = None;
            let _ = ctx.run_ui(
                egui::RawInput {
                    focused,
                    events,
                    ..Default::default()
                },
                |ui| chord = device.sample(ui),
            );
            chord
        }
    }

    #[test]
    fn touch_rebind_requires_a_fresh_contact_and_its_own_release() {
        use egui::TouchPhase::{End, Move, Start};

        let mut record = touch_recorder();
        assert_eq!(
            record(
                true,
                vec![touch(1, 1, Start, INSIDE), touch(1, 1, End, INSIDE)]
            ),
            None
        );
        assert_eq!(record(true, vec![touch(1, 1, End, INSIDE)]), None);
        assert_eq!(
            record(
                true,
                vec![
                    click(INSIDE, true),
                    touch(1, 1, Start, OUTSIDE),
                    touch(1, 1, End, INSIDE),
                ]
            ),
            None
        );
        assert_eq!(
            record(
                true,
                vec![
                    touch(1, 2, Start, INSIDE),
                    touch(1, 2, Move, egui::pos2(51.0, 68.0)),
                    touch(2, 2, Start, INSIDE),
                    touch(2, 2, End, INSIDE),
                    touch(1, 3, Start, INSIDE),
                    touch(1, 3, End, INSIDE),
                ]
            ),
            None
        );
        assert_eq!(
            record(
                true,
                vec![
                    touch(1, 2, Move, egui::pos2(95.0, 21.0)),
                    touch(1, 2, End, INSIDE),
                ]
            ),
            Some((Control::Touch(TouchControl::Down), Modifiers::default()))
        );
    }

    #[test]
    fn touch_rebind_discards_canceled_and_unfocused_contacts() {
        use egui::TouchPhase::{Cancel, End, Move, Start};

        let mut record = touch_recorder();
        assert_eq!(record(true, vec![]), None);
        assert_eq!(
            record(
                true,
                vec![
                    touch(1, 1, Start, INSIDE),
                    touch(1, 1, Cancel, INSIDE),
                    touch(1, 1, End, INSIDE),
                    touch(1, 2, Start, INSIDE),
                ]
            ),
            None
        );
        assert_eq!(record(false, vec![touch(1, 2, End, INSIDE)]), None);
        assert_eq!(record(true, vec![touch(1, 2, End, INSIDE)]), None);
        assert_eq!(
            record(
                true,
                vec![
                    touch(1, 3, Start, INSIDE),
                    touch(1, 3, End, egui::pos2(f32::NAN, 20.0)),
                    touch(1, 4, Start, INSIDE),
                    touch(1, 4, Move, egui::pos2(f32::NAN, 20.0)),
                    touch(1, 4, End, INSIDE),
                ]
            ),
            None
        );
        assert_eq!(
            record(
                true,
                vec![touch(1, 5, Start, INSIDE), touch(1, 5, End, INSIDE)]
            ),
            Some((Control::Touch(TouchControl::Tap), Modifiers::default()))
        );
    }

    #[test]
    fn mouse_rebind_requires_a_press_inside_the_capture_area() {
        let events = [click(OUTSIDE, true), click(INSIDE, false)];
        assert_eq!(mouse_chord(None, AREA, &events), None);
        let events = [
            touch(1, 1, egui::TouchPhase::Start, INSIDE),
            egui::Event::PointerMoved(INSIDE),
            egui::Event::PointerButton {
                pos: INSIDE,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            click(INSIDE, true),
        ];
        assert_eq!(
            mouse_chord(None, AREA, &events),
            Some((
                Control::Mouse(MouseControl::Right),
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            )),
        );
    }

    #[test]
    fn mouse_rebind_checks_the_pointer_position_at_the_wheel_event() {
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::CTRL,
        };
        let movement = egui::Event::PointerMoved(INSIDE);
        let events = [wheel.clone(), movement.clone()];
        assert_eq!(mouse_chord(Some(OUTSIDE), AREA, &events), None);
        let events = [movement, wheel];
        assert_eq!(
            mouse_chord(Some(OUTSIDE), AREA, &events),
            Some((
                Control::Mouse(MouseControl::WheelUp),
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            )),
        );
    }
}
