use eframe::egui;

const TAP_SECONDS: f64 = 0.3;
const BETWEEN_SECONDS: f64 = 0.42;

#[derive(Default)]
pub(super) struct DoubleShift {
    pressed_at: Option<f64>,
    released_at: Option<f64>,
    held: bool,
    frame: Option<u64>,
}

impl DoubleShift {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn observe(&mut self, ctx: &egui::Context, enabled: bool) -> bool {
        let frame = ctx.cumulative_frame_nr();
        if self.frame == Some(frame) {
            return false;
        }
        if self.frame != Some(frame.saturating_sub(1)) {
            self.pressed_at = None;
            self.released_at = None;
        }
        self.frame = Some(frame);
        ctx.input(|input| {
            use egui::{Event, Key};
            let modifiers = input.modifiers;
            let isolated = enabled
                && input.focused
                && !(modifiers.alt || modifiers.ctrl || modifiers.command || modifiers.mac_cmd)
                && !input.pointer.any_down()
                && !input.raw.events.iter().any(|event| {
                    matches!(
                    event,
                        Event::Key { key, .. }
                            if !matches!(key, Key::ShiftLeft | Key::ShiftRight)
                    ) || matches!(
                        event,
                        Event::Ime(_)
                            | Event::Text(_)
                            | Event::PointerButton { .. }
                            | Event::MouseWheel { .. }
                            | Event::WindowFocused(false)
                    )
                });
            if !isolated {
                return self.sample(input.time, modifiers.shift, false);
            }
            let mut fired = false;
            let mut saw_key = false;
            for event in &input.raw.events {
                if let Event::Key {
                    key: Key::ShiftLeft | Key::ShiftRight,
                    pressed,
                    repeat: false,
                    ..
                } = event
                {
                    saw_key = true;
                    let overlapping = *pressed && self.held;
                    if overlapping {
                        fired = false;
                    }
                    fired |= self.sample(input.time, *pressed, !overlapping);
                }
            }
            if !saw_key {
                return self.sample(input.time, modifiers.shift, true);
            }
            if self.held != modifiers.shift {
                return self.sample(input.time, modifiers.shift, false);
            }
            fired
        })
    }

    fn sample(&mut self, now: f64, held: bool, isolated: bool) -> bool {
        let was_held = std::mem::replace(&mut self.held, held);
        if !isolated {
            self.pressed_at = None;
            self.released_at = None;
            return false;
        }
        if held && !was_held {
            self.pressed_at = Some(now);
        }
        if held || !was_held {
            return false;
        }
        let Some(press) = self.pressed_at.take() else {
            return false;
        };
        if now - press > TAP_SECONDS {
            self.released_at = None;
            return false;
        }
        let paired = self
            .released_at
            .is_some_and(|release| press - release <= BETWEEN_SECONDS);
        self.released_at = (!paired).then_some(now);
        paired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_isolated_shift_taps_open_and_chords_interrupt() {
        let mut tap = DoubleShift::default();
        assert!(!tap.sample(0.0, true, true));
        assert!(!tap.sample(0.1, false, true));
        assert!(!tap.sample(0.2, true, true));
        assert!(tap.sample(0.25, false, true));

        assert!(!tap.sample(0.4, true, true));
        assert!(!tap.sample(0.5, false, true));
        assert!(!tap.sample(0.6, true, true));
        assert!(!tap.sample(0.65, true, false));
        assert!(!tap.sample(0.7, false, true));

        assert!(!tap.sample(0.8, true, true));
        assert!(!tap.sample(1.2, false, true));
        assert!(!tap.sample(1.3, true, true));
        assert!(!tap.sample(1.4, false, true));
        assert!(!tap.sample(2.0, true, true));
        assert!(!tap.sample(2.1, false, true));
    }

    #[test]
    fn a_new_tap_after_a_modal_starts_a_fresh_pair() {
        let context = egui::Context::default();
        let mut tap = DoubleShift::default();
        let mut observe = |time, shift, modal: bool| {
            let mut fired = false;
            let _ = context.run_ui(
                egui::RawInput {
                    time: Some(time),
                    modifiers: egui::Modifiers {
                        shift,
                        ..egui::Modifiers::NONE
                    },
                    ..Default::default()
                },
                |_| {
                    if !modal {
                        fired |= tap.observe(&context, true);
                    }
                },
            );
            fired
        };
        assert!(!observe(0.0, true, false));
        assert!(!observe(0.05, false, false));
        assert!(!observe(0.1, false, true));
        assert!(!observe(0.15, true, false));
        assert!(!observe(0.2, false, false));
        assert!(!observe(0.25, true, false));
        assert!(observe(0.3, false, false));
    }

    #[test]
    fn native_shift_events_can_share_a_frame_but_a_letter_cancels_the_pair() {
        use egui::{Event, Key, Modifiers, RawInput};
        let context = egui::Context::default();
        let mut tap = DoubleShift::default();
        let events = |include_letter: bool| {
            [true, false, true, false]
                .into_iter()
                .map(|pressed| Event::Key {
                    key: Key::ShiftLeft,
                    physical_key: Some(Key::ShiftLeft),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .chain(include_letter.then_some(Event::Text("X".into())))
                .collect()
        };
        let mut observe = |events| {
            let mut fired = false;
            let _ = context.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |_| {
                    fired |= tap.observe(&context, true);
                },
            );
            fired
        };
        assert!(!observe(events(true)));
        assert!(observe(events(false)));
    }
}
