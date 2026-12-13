use super::*;

struct Trial {
    dir: tempfile::TempDir,
    layout: Layout,
    ctx: egui::Context,
    size: f32,
    time: f64,
    vertical: bool,
}

impl Trial {
    fn new(vertical: bool, fraction: f32, scale: f32) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let (mut layout, _) = Layout::load(dir.path());
        layout.docks = DockState::new(vec![Panel::Project]);
        let tree = layout.docks.main_surface_mut();
        if vertical {
            tree.split_below(NodeIndex::root(), fraction, vec![Panel::Hierarchy]);
        } else {
            tree.split_right(NodeIndex::root(), fraction, vec![Panel::Hierarchy]);
        }
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(scale);
        let mut trial = Self {
            dir,
            layout,
            ctx,
            size: 400.0,
            time: 0.0,
            vertical,
        };
        for _ in 0..4 {
            trial.frame(vec![]);
        }
        Ok(trial)
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 1.0 / 30.0;
        let _ = self.ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    egui::Vec2::splat(self.size),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| show_docks(ui, &mut self.layout, &mut TestTabs::default()),
        );
    }

    fn point(&self, axis: f32) -> Pos2 {
        if self.vertical {
            Pos2::new(170.0, axis)
        } else {
            Pos2::new(axis, 170.0)
        }
    }

    fn position(&self) -> f32 {
        let path = self
            .layout
            .docks
            .find_tab(&Panel::Hierarchy)
            .unwrap()
            .node_path();
        let rect = self.layout.docks[path].rect().unwrap();
        (if self.vertical {
            rect.top()
        } else {
            rect.left()
        }) - theme::SPLITTER_WIDTH * 0.5
    }

    fn press(&mut self) {
        let p = self.point(self.position());
        self.frame(vec![Event::PointerMoved(p)]);
        self.frame(vec![button(p, true)]);
    }

    fn check(&mut self, expected: f32) -> Result<()> {
        self.frame(vec![]);
        let saved = self.layout.snapshot()?;
        let actual = self.position();
        assert!(
            (actual - expected).abs() <= 0.5,
            "divider at {actual}, wanted {expected}"
        );
        self.frame(vec![]);
        assert_eq!(self.layout.snapshot()?, saved);
        self.layout.save_if_changed()?;
        let (reopened, error) = Layout::load(self.dir.path());
        assert!(error.is_none());
        assert_eq!(reopened.snapshot()?, saved);
        Ok(())
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn final_divider_motion_matches_a_held_drag_on_both_axes() -> Result<()> {
    for vertical in [true, false] {
        for scale in [1.25, 1.5, 2.0] {
            for held in [true, false] {
                let mut trial = Trial::new(vertical, 0.5, scale)?;
                trial.press();
                for offset in [9.0, 18.0, 27.0] {
                    trial.frame(vec![Event::PointerMoved(trial.point(200.0 - offset))]);
                }
                let end = trial.point(164.0);
                if held {
                    trial.frame(vec![Event::PointerMoved(end)]);
                    trial.frame(vec![button(end, false)]);
                } else {
                    trial.frame(vec![
                        Event::PointerMoved(end),
                        button(end, false),
                        Event::PointerMoved(trial.point(230.0)),
                    ]);
                }
                trial.check(164.0)?;
            }
        }
    }
    Ok(())
}

#[test]
fn divider_can_move_on_button_up_after_a_confirmed_press() -> Result<()> {
    for moved in [false, true] {
        let mut trial = Trial::new(false, 0.5, 1.0)?;
        trial.press();
        let end = trial.point(233.0);
        let mut events = Vec::new();
        if moved {
            events.push(Event::PointerMoved(end));
        }
        events.push(button(end, false));
        trial.frame(events);
        trial.check(233.0)?;
    }
    Ok(())
}

#[test]
fn divider_release_respects_limits_and_preserves_a_clamped_preference() -> Result<()> {
    for (initial, target, expected) in [
        (0.5, 15.0, 95.0),
        (0.5, 380.0, 305.0),
        (0.9, 350.0, 305.0),
        (0.9, 280.0, 280.0),
    ] {
        let mut trial = Trial::new(true, initial, 1.0)?;
        let original = trial.layout.snapshot()?;
        trial.press();
        let end = trial.point(target);
        trial.frame(vec![Event::PointerMoved(end), button(end, false)]);
        trial.check(expected)?;
        if initial > 0.8 && target > 305.0 {
            assert_eq!(trial.layout.snapshot()?, original);
        }
    }
    Ok(())
}

#[test]
fn divider_release_requires_an_uninterrupted_gesture() -> Result<()> {
    for interrupted in [
        "escape",
        "focus",
        "leave",
        "resize",
        "scale",
        "other button",
        "replaced",
        "layout edit",
    ] {
        let mut trial = Trial::new(false, 0.5, 1.0)?;
        trial.press();
        let end = trial.point(225.0);
        let mut events = Vec::new();
        match interrupted {
            "escape" => events.push(Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }),
            "focus" => events.push(Event::WindowFocused(false)),
            "leave" => events.push(Event::PointerGone),
            "resize" => trial.size = 500.0,
            "scale" => trial.ctx.set_pixels_per_point(1.5),
            "other button" => events.push(Event::PointerButton {
                pos: end,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }),
            "replaced" => {
                let tree = trial.layout.docks.main_surface_mut();
                let tabs = tree[NodeIndex::root().left()].tabs_mut().unwrap();
                tabs[0] = Panel::Inspector;
            }
            "layout edit" => {
                let mut edited = trial.layout.snapshot()?;
                edited["root"]["fraction"] = 0.6.into();
                trial.layout.apply_snapshot(edited)?;
            }
            _ => unreachable!(),
        }
        let before = trial.layout.snapshot()?;
        events.extend([Event::PointerMoved(end), button(end, false)]);
        trial.frame(events);
        assert_eq!(trial.layout.snapshot()?, before, "{interrupted}");
    }
    Ok(())
}

#[test]
fn divider_release_ignores_click_jitter_and_unowned_gestures() -> Result<()> {
    let mut trial = Trial::new(false, 0.5, 1.0)?;
    let end = trial.point(240.0);
    trial.frame(vec![button(end, false)]);
    trial.frame(vec![
        button(trial.point(200.0), true),
        Event::PointerMoved(end),
        button(end, false),
    ]);
    trial.frame(vec![Event::PointerMoved(trial.point(165.0))]);
    trial.frame(vec![button(trial.point(165.0), true)]);
    trial.frame(vec![Event::PointerMoved(end), button(end, false)]);
    trial.press();
    trial.frame(vec![button(trial.point(202.0), false)]);
    trial.check(200.0)
}

#[test]
fn divider_drag_threshold_is_measured_from_the_press() -> Result<()> {
    for (end, expected) in [(195.0, 200.0), (210.0, 205.0)] {
        let mut trial = Trial::new(false, 0.5, 1.0)?;
        trial.press();
        trial.frame(vec![Event::PointerMoved(trial.point(205.0))]);
        trial.frame(vec![
            Event::PointerMoved(trial.point(end)),
            button(trial.point(end), false),
        ]);
        trial.check(expected)?;
    }
    Ok(())
}

#[test]
fn hover_after_press_does_not_give_a_divider_release_ownership() -> Result<()> {
    let mut trial = Trial::new(false, 0.5, 1.0)?;
    let outside = trial.point(165.0);
    let divider = trial.point(200.0);
    trial.frame(vec![Event::PointerMoved(divider)]);
    trial.frame(vec![button(outside, true), Event::PointerMoved(divider)]);
    let at_release = trial.position();
    trial.frame(vec![button(trial.point(230.0), false)]);
    trial.check(at_release)
}
