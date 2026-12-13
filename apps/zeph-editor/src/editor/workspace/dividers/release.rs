use eframe::egui::{self, Event, Id, PointerButton, Pos2, Rect, emath::GuiRounding as _};
use egui_dock::{NodeIndex, Tree};

use super::{super::theme, EXTRA_INTERACT, Panel, Preferences};

#[derive(Clone, Copy)]
struct Held {
    response: Id,
    split: Id,
    rect: Rect,
    fraction: f32,
    scale: f32,
    pass: u64,
    origin: Pos2,
    position: Pos2,
    dragged: bool,
}

enum Sample {
    Press(Pos2),
    Move,
    Release(Pos2),
}

fn sample(input: &egui::InputState) -> Option<(Sample, Pos2)> {
    use PointerButton::{Extra1, Extra2, Middle, Primary, Secondary};
    let pointer = &input.pointer;
    if !input.focused
        || !(pointer.primary_down() || pointer.primary_released())
        || [Secondary, Middle, Extra1, Extra2]
            .into_iter()
            .any(|b| pointer.button_down(b))
    {
        return None;
    }
    let mut sample = Sample::Move;
    for event in &input.raw.events {
        match event {
            Event::PointerButton {
                button: Primary,
                pressed,
                pos,
                ..
            } if matches!(sample, Sample::Move) => {
                sample = if *pressed {
                    Sample::Press(*pos)
                } else {
                    Sample::Release(*pos)
                };
            }
            Event::PointerButton { .. }
            | Event::WindowFocused(false)
            | Event::PointerGone
            | Event::Key {
                key: egui::Key::Escape,
                pressed: true,
                ..
            } => return None,
            _ => {}
        }
    }
    // A hover move later in this batch does not belong to the drag.
    let position = match sample {
        Sample::Release(pos) => pos,
        _ => pointer.latest_pos()?,
    };
    position.is_finite().then_some((sample, position))
}

fn pressed_separator(ctx: &egui::Context, origin: Pos2) -> Option<egui::Response> {
    let hovered =
        ctx.interaction_snapshot(|snapshot| snapshot.hovered.iter().copied().collect::<Vec<_>>());
    hovered
        .into_iter()
        .filter_map(|id| ctx.read_response(id))
        .find(|r| {
            r.sense.senses_drag()
                && r.sense.senses_click()
                && r.is_pointer_button_down_on()
                && r.interact_rect.contains(origin)
        })
}

// egui_dock applies drag_delta while held. egui clears that delta on the release pass.
pub(super) fn motion(
    ui: &egui::Ui,
    dock: Id,
    tree: &Tree<Panel>,
    before: &Preferences,
    after: &Preferences,
) -> Option<(NodeIndex, f32)> {
    let ctx = ui.ctx();
    let (sample, position) = ctx.input(sample)?;
    if ctx.layer_transform_to_global(ui.layer_id()).is_some() {
        return None;
    }
    let key = dock.with((ctx.viewport_id(), "held-divider"));
    let pass = ctx.cumulative_pass_nr();
    let scale = ctx.pixels_per_point();
    let prior = ctx.data(|data| data.get_temp::<Held>(key)).filter(|held| {
        !matches!(sample, Sample::Press(_)) && held.pass + 1 == pass && held.scale == scale
    });
    let (response, origin) = match sample {
        Sample::Press(pos) => (pressed_separator(ctx, pos)?, pos),
        _ => (ctx.read_response(prior?.response)?, prior?.origin),
    };
    if !response.enabled()
        || response.layer_id != ui.layer_id()
        || response.double_clicked()
        || response.triple_clicked()
    {
        return None;
    }
    let (i, old) = before.splits.iter().enumerate().find(|(_, split)| {
        let mut bounds = tree[split.index].rect().unwrap();
        let axis = usize::from(split.vertical);
        let middle = bounds.min[axis] + bounds.size()[axis] * split.constrained(split.fraction);
        let radius = (theme::SPLITTER_WIDTH + EXTRA_INTERACT) * 0.5;
        bounds.min[axis] = middle - radius;
        bounds.max[axis] = middle + radius;
        bounds.round_ui() == response.rect
    })?;
    let new = &after.splits[i];
    let rect = tree[old.index].rect()?;
    let split = dock.with((
        old.index,
        old.vertical,
        &before.panels[old.first.clone()],
        &before.panels[old.second.clone()],
    ));
    if new.extent <= 0.0
        || prior.is_some_and(|held| {
            held.rect != rect
                || held.split != split
                || held.fraction != old.constrained(old.fraction)
        })
    {
        return None;
    }
    if !matches!(sample, Sample::Release(_)) {
        if response.is_pointer_button_down_on() {
            let held = Held {
                response: response.id,
                split,
                rect,
                fraction: new.fraction,
                scale,
                pass,
                origin,
                position,
                dragged: response.dragged(),
            };
            ctx.data_mut(|data| data.insert_temp(key, held));
        }
        return None;
    }
    let held = prior?;
    if held.dragged {
        if !response.drag_stopped_by(PointerButton::Primary) {
            return None;
        }
    } else if ctx.drag_stopped_id().is_some()
        || position.distance(origin) <= ctx.options(|o| o.input_options.max_click_dist)
    {
        return None;
    }
    let delta = (position - held.position)[usize::from(new.vertical)];
    Some((
        new.index,
        new.constrained(new.fraction + delta / new.extent),
    ))
}
