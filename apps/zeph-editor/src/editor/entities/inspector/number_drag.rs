use std::ops::RangeInclusive;

use eframe::egui;
use zeph_render::editing::EntityPropertyEdit;

use super::{AxisField, DragUpdate, InspectorEdit};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NumberField {
    Transform(AxisField),
    Component(&'static str, &'static str),
}

#[derive(Clone, Copy)]
pub(super) struct NumberDrag {
    pub(super) field: NumberField,
    pub(super) value: f32,
    original: f32,
    pointer: egui::Pos2,
    travel: f64,
}

pub(super) struct DragSample {
    pub(super) released: bool,
    update: NumberUpdate,
}

enum NumberUpdate {
    Unchanged,
    Restore,
    Preview(f32),
}

#[derive(Clone, Copy)]
struct PointerSample {
    pos: egui::Pos2,
    modifiers: egui::Modifiers,
    released: bool,
}

impl DragSample {
    pub(super) fn edit(self, property: impl FnOnce(f32) -> EntityPropertyEdit) -> InspectorEdit {
        let update = match self.update {
            NumberUpdate::Unchanged => DragUpdate::Unchanged,
            NumberUpdate::Restore => DragUpdate::Restore,
            NumberUpdate::Preview(value) => DragUpdate::Preview(property(value)),
        };
        InspectorEdit::Drag {
            update,
            released: self.released,
        }
    }
}

impl NumberDrag {
    fn new(field: NumberField, original: f32, pointer: egui::Pos2) -> Self {
        Self {
            field,
            value: original,
            original,
            pointer,
            travel: 0.0,
        }
    }

    pub(super) fn begin(
        field: NumberField,
        original: f32,
        response: &egui::Response,
    ) -> Option<Self> {
        if !response.drag_started_by(egui::PointerButton::Primary) {
            return None;
        }
        let pointer = response.ctx.input(|input| input.pointer.press_origin())?;
        press_hits(response, pointer).then(|| Self::new(field, original, pointer))
    }

    fn sample(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        speed: f64,
        range: RangeInclusive<f32>,
        initial_motion: Option<PointerSample>,
    ) -> Option<DragSample> {
        let released = initial_motion.map_or_else(
            || response.drag_stopped_by(egui::PointerButton::Primary),
            |pointer| pointer.released,
        );
        if initial_motion.is_none()
            && !released
            && !response.dragged_by(egui::PointerButton::Primary)
        {
            return None;
        }
        let (position, shift, aim_radius) = ui.input(|input| {
            let (position, modifiers) = if let Some(pointer) = initial_motion {
                (pointer.pos, pointer.modifiers)
            } else if released {
                input.events.iter().rev().find_map(|event| {
                    let (pos, pressed, modifiers) = primary_button(event)?;
                    (!pressed).then_some((pos, modifiers))
                })?
            } else {
                (input.pointer.latest_pos()?, input.modifiers)
            };
            Some((position, modifiers.shift_only(), input.aim_radius()))
        })?;
        // DragValue ignores movement on the release frame.
        let delta_x = f64::from(position.x) - f64::from(self.pointer.x);
        let delta_y = f64::from(position.y) - f64::from(self.pointer.y);
        self.pointer = position;
        let scaling = response
            .ctx
            .layer_transform_from_global(response.layer_id)
            .map_or(1.0, |transform| f64::from(transform.scaling));
        let precision_speed = if shift { speed / 10.0 } else { speed };
        let movement = (delta_x - delta_y) * scaling * (precision_speed / speed);
        let mut update = NumberUpdate::Unchanged;
        if movement != 0.0 {
            self.travel += movement;
            let value = if self.travel == 0.0 {
                self.original
            } else {
                let precise = f64::from(self.original) + self.travel * speed;
                let aim = f64::from(aim_radius) * precision_speed;
                let decimals = (f64::from(aim_radius) / speed)
                    .log10()
                    .ceil()
                    .clamp(0.0, 15.0);
                let decimals = decimals as usize + usize::from(shift);
                let rounded =
                    egui::emath::smart_aim::best_in_range_f64(precise - aim, precise + aim);
                (egui::emath::round_to_decimals(rounded, decimals) as f32)
                    .clamp(*range.start(), *range.end())
            };
            if value.to_bits() != self.value.to_bits() {
                self.value = value;
                update = if value.to_bits() == self.original.to_bits() {
                    NumberUpdate::Restore
                } else {
                    NumberUpdate::Preview(value)
                };
            }
        }
        Some(DragSample { released, update })
    }
}

fn primary_button(event: &egui::Event) -> Option<(egui::Pos2, bool, egui::Modifiers)> {
    match *event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        } => Some((pos, pressed, modifiers)),
        _ => None,
    }
}

fn press_hits(response: &egui::Response, press: egui::Pos2) -> bool {
    let local = response
        .ctx
        .layer_transform_from_global(response.layer_id)
        .map_or(press, |transform| transform * press);
    response.interact_rect.contains(local)
        && response.ctx.layer_id_at(press) == Some(response.layer_id)
}

// Motion can leave the field before egui resolves the press.
fn drag_from_press(
    ui: &egui::Ui,
    response: &egui::Response,
) -> Option<(egui::Pos2, PointerSample)> {
    let (press, pointer) = ui.input(|input| {
        let button = egui::PointerButton::Primary;
        if !input.pointer.button_pressed(button) {
            return None;
        }
        let mut press = None;
        let mut release = None;
        for (pos, pressed, modifiers) in input.events.iter().filter_map(primary_button) {
            if pressed {
                press = Some(pos);
                release = None;
            } else {
                release = Some(PointerSample {
                    pos,
                    modifiers,
                    released: true,
                });
            }
        }
        let pointer = release.or_else(|| {
            Some(PointerSample {
                pos: input.pointer.latest_pos()?,
                modifiers: input.modifiers,
                released: false,
            })
        })?;
        Some((press?, pointer))
    })?;
    let click_distance = ui
        .ctx()
        .options(|options| options.input_options.max_click_dist);
    if press.distance(pointer.pos) <= click_distance
        || ui.ctx().any_popup_open()
        || response.has_focus()
        || !response.sense.senses_drag()
        || !press_hits(response, press)
    {
        return None;
    }
    let frame = ui.ctx().cumulative_frame_nr();
    let id = response.id.with("number-drag-press");
    ui.ctx().data_mut(|data| {
        if data.get_temp::<u64>(id) == Some(frame) {
            None
        } else {
            data.insert_temp(id, frame);
            Some((press, pointer))
        }
    })
}

pub(super) fn sample(
    drag: &mut Option<NumberDrag>,
    field: NumberField,
    current: f32,
    ui: &egui::Ui,
    response: &egui::Response,
    speed: f64,
    range: RangeInclusive<f32>,
) -> Option<DragSample> {
    if !response.enabled() || !ui.is_rect_visible(response.rect) {
        return None;
    }
    let mut initial_motion = None;
    if drag.is_none() {
        *drag = NumberDrag::begin(field, current, response);
        if drag.is_none()
            && let Some((press, pointer)) = drag_from_press(ui, response)
        {
            *drag = Some(NumberDrag::new(field, current, press));
            if !pointer.released {
                ui.ctx().set_dragged_id(response.id);
            }
            initial_motion = Some(pointer);
        }
    }
    let active = drag.as_mut().filter(|drag| drag.field == field)?;
    let sample = active.sample(ui, response, speed, range, initial_motion)?;
    if sample.released {
        *drag = None;
    }
    Some(sample)
}
