use anyhow::Result;
use eframe::egui;
use zeph_input::{Control, Event, Modifiers, Router, TouchControl, TouchGesture};
use zeph_ui::menu::{Menu, PointerPhase, TouchScope, touch_pointer_id};

use super::{Capture, TOUCH, menu_position};

type ContactId = (egui::TouchDeviceId, egui::TouchId);

#[derive(Clone, Copy)]
pub(in crate::editor::input) struct TouchEvent {
    pub id: ContactId,
    pub phase: egui::TouchPhase,
    pub pos: egui::Pos2,
}

impl TouchEvent {
    pub fn from_egui(event: &egui::Event) -> Option<Self> {
        let egui::Event::Touch {
            device_id,
            id,
            phase,
            pos,
            ..
        } = *event
        else {
            return None;
        };
        Some(Self {
            id: (device_id, id),
            phase,
            pos,
        })
    }
}

#[derive(Default)]
pub(in crate::editor::input) struct Contact {
    active: Option<(ContactId, TouchGesture)>,
}

pub(in crate::editor::input) enum Update {
    Move([bool; 4]),
    End(Option<TouchControl>),
    Cancel,
}

impl Contact {
    fn is_owner(&self, event: TouchEvent) -> bool {
        self.active.as_ref().is_some_and(|(id, _)| *id == event.id)
    }

    pub fn clear(&mut self) {
        self.active = None;
    }

    pub fn sample(&mut self, event: TouchEvent, area: egui::Rect) -> Option<Update> {
        self.sample_gesture(event, area, false)
    }

    fn sample_gesture(
        &mut self,
        event: TouchEvent,
        area: egui::Rect,
        menu_gesture: bool,
    ) -> Option<Update> {
        let position = [event.pos.x.into(), event.pos.y.into()];
        if event.phase == egui::TouchPhase::Start {
            if self.active.is_none() && event.pos.is_finite() && area.contains(event.pos) {
                self.active = Some((event.id, TouchGesture::new(position)));
            }
            return None;
        }
        if !self.is_owner(event) {
            return None;
        }
        match event.phase {
            egui::TouchPhase::Move => self
                .active
                .as_mut()
                .map(|(_, gesture)| Update::Move(gesture.moved(position, 1.0))),
            egui::TouchPhase::End => self.active.take().map(|(_, gesture)| {
                let control = if menu_gesture {
                    gesture.finish_menu(position, 1.0)
                } else {
                    gesture.finish(position, 1.0)
                };
                Update::End(control)
            }),
            egui::TouchPhase::Cancel => {
                self.clear();
                Some(Update::Cancel)
            }
            egui::TouchPhase::Start => None,
        }
    }
}

#[derive(Default)]
pub(super) struct GameplayTouch {
    contact: Contact,
    directions: [bool; 4],
    scope: TouchScope,
}

impl GameplayTouch {
    pub(super) fn route(
        &mut self,
        router: &mut Router,
        menu: Option<&mut Menu>,
        event: TouchEvent,
        area: egui::Rect,
        dimensions: [f32; 2],
    ) -> Result<bool> {
        self.sync_scope(
            menu.as_deref()
                .map_or(TouchScope::Gameplay, Menu::touch_scope),
            router,
        );
        let (device, id) = event.id;
        let pointer = touch_pointer_id(device.0, id.0);
        if let Some(menu) = menu
            && !self.contact.is_owner(event)
            && (event.phase != egui::TouchPhase::Start || area.contains(event.pos))
            && let Some((phase, pos)) = menu_pointer(event, area)
            && let Some(position) = menu_position(area, pos, dimensions)
            && menu.owns_touch_pointer(pointer, phase, position)
        {
            Capture::route_pointer(menu, router, area, pointer, phase, pos, dimensions)?;
            self.sync_scope(menu.touch_scope(), router);
            return Ok(false);
        }
        self.sample(router, event, area)
    }

    pub(super) fn sync_scope(&mut self, scope: TouchScope, router: &mut Router) {
        if self.scope != scope {
            self.contact.clear();
            self.directions = [false; 4];
            router.clear_device(TOUCH);
            self.scope = scope;
        }
    }

    fn sample(&mut self, router: &mut Router, event: TouchEvent, area: egui::Rect) -> Result<bool> {
        if matches!(self.scope, TouchScope::PointerOnly | TouchScope::TextEntry) {
            return Ok(false);
        }
        let menu_gesture = matches!(self.scope, TouchScope::Menu(_));
        let Some(update) = self.contact.sample_gesture(event, area, menu_gesture) else {
            return Ok(false);
        };
        if menu_gesture {
            return match update {
                Update::End(Some(control)) => router.touch_pulse(control),
                _ => Ok(false),
            };
        }
        let directions = match update {
            Update::Move(directions) => directions,
            Update::End(_) | Update::Cancel => [false; 4],
        };
        for (index, control) in TouchControl::DRAG_DIRECTIONS.into_iter().enumerate() {
            if self.directions[index] != directions[index] {
                router.event(Event::Button {
                    device: TOUCH,
                    control: Control::Touch(control),
                    pressed: directions[index],
                    modifiers: Modifiers::default(),
                })?;
            }
        }
        self.directions = directions;
        if matches!(update, Update::End(Some(TouchControl::Tap))) {
            return router.touch_pulse(TouchControl::Tap);
        }
        Ok(false)
    }
}

fn menu_pointer(event: TouchEvent, area: egui::Rect) -> Option<(PointerPhase, egui::Pos2)> {
    if !event.pos.is_finite() {
        return matches!(
            event.phase,
            egui::TouchPhase::End | egui::TouchPhase::Cancel
        )
        .then_some((PointerPhase::Cancel, area.min));
    }
    let phase = match event.phase {
        egui::TouchPhase::Start => PointerPhase::Down,
        egui::TouchPhase::Move => PointerPhase::Move,
        egui::TouchPhase::End => PointerPhase::Up,
        egui::TouchPhase::Cancel => PointerPhase::Cancel,
    };
    Some((phase, event.pos))
}

pub(in crate::editor) fn window_focused(input: &egui::InputState) -> bool {
    input.focused
        && !input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::WindowFocused(false)))
}

pub(super) fn has_touch(input: &egui::InputState) -> bool {
    input
        .events
        .iter()
        .any(|event| matches!(event, egui::Event::Touch { .. }))
}

pub(in crate::editor::input) fn emulated_pointer(events: &[egui::Event], index: usize) -> bool {
    use egui::{Event, PointerButton::Primary, TouchPhase};
    let before = &events[..index];
    // egui-winit appends the emulated pointer events directly after their touch event.
    match (&events[index], before) {
        (
            Event::PointerMoved(pos),
            [
                ..,
                Event::Touch {
                    phase: TouchPhase::Start | TouchPhase::Move,
                    pos: touch,
                    ..
                },
            ],
        ) => pos == touch,
        (
            Event::PointerButton {
                button: Primary,
                pressed: true,
                pos,
                ..
            },
            [
                ..,
                Event::Touch {
                    phase: TouchPhase::Start,
                    pos: touch,
                    ..
                },
                Event::PointerMoved(pointer),
            ],
        ) => pos == touch && pos == pointer,
        (
            Event::PointerButton {
                button: Primary,
                pressed: false,
                ..
            },
            [
                ..,
                Event::Touch {
                    phase: TouchPhase::End,
                    ..
                },
            ],
        ) => matches!(events.get(index + 1), Some(Event::PointerGone)),
        (
            Event::PointerGone,
            [
                ..,
                Event::Touch {
                    phase: TouchPhase::End | TouchPhase::Cancel,
                    ..
                },
            ]
            | [
                ..,
                Event::Touch {
                    phase: TouchPhase::End,
                    ..
                },
                Event::PointerButton {
                    button: Primary,
                    pressed: false,
                    ..
                },
            ],
        ) => true,
        _ => false,
    }
}

pub(in crate::editor) fn pointer_left_window(
    events: &[egui::Event],
    start: usize,
) -> Option<usize> {
    (start..events.len()).find(|&index| {
        matches!(events[index], egui::Event::PointerGone) && !emulated_pointer(events, index)
    })
}
