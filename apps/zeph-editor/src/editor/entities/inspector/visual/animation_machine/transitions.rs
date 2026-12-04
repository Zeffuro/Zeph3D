use eframe::egui;
use zeph_render::{AnimationState, AnimationTransition};

use super::{ConditionOptions, MachineDraft, choose_state, property_row};

pub(super) struct Rows {
    rows: Vec<Row>,
    next_id: usize,
    reveal: Option<usize>,
}

struct Row {
    id: usize,
    open: bool,
}

impl Rows {
    pub(super) fn new(count: usize) -> Self {
        Self {
            rows: (0..count)
                .map(|id| Row {
                    id,
                    open: count == 1,
                })
                .collect(),
            next_id: count,
            reveal: None,
        }
    }
}

impl MachineDraft {
    pub(super) fn add_transition(&mut self, transition: AnimationTransition) {
        self.graph.transitions.push(transition);
        let rows = &mut self.transition_rows;
        let id = rows.next_id;
        rows.next_id += 1;
        rows.rows.push(Row { id, open: true });
        rows.reveal = Some(id);
    }

    pub(super) fn remove_transition(&mut self, index: usize) {
        self.graph.transitions.remove(index);
        self.transition_rows.rows.remove(index);
    }

    pub(super) fn transition_fields(
        &mut self,
        ui: &mut egui::Ui,
        options: &ConditionOptions<'_>,
        shared: bool,
    ) {
        let mut edit = None;
        let count = self.graph.transitions.len();
        if count > 1 {
            ui.weak("The first matching transition from the active state wins.");
        }
        let reveal = self.transition_rows.reveal.take();
        for (index, (transition, row)) in self
            .graph
            .transitions
            .iter_mut()
            .zip(&mut self.transition_rows.rows)
            .enumerate()
        {
            let name = |key| state_name(key, &self.graph.states, &self.names);
            let id = ui.make_persistent_id(("animation-transition", row.id));
            let header = header(
                ui,
                id,
                index,
                name(&transition.from),
                name(&transition.to),
                row.open,
            );
            if header.clicked() {
                row.open = !row.open;
            }
            if reveal == Some(row.id) {
                header.scroll_to_me(Some(egui::Align::Min));
            }
            if !row.open {
                continue;
            }
            ui.scope_builder(egui::UiBuilder::new().id(id.with("body")), |ui| {
                ui.indent("properties", |ui| {
                    choose_state(
                        ui,
                        "From",
                        &mut transition.from,
                        &self.graph.states,
                        &self.names,
                    );
                    choose_state(
                        ui,
                        "To",
                        &mut transition.to,
                        &self.graph.states,
                        &self.names,
                    );
                    options.show(ui, transition, shared, &self.graph.inputs);
                    crossfade_field(ui, transition, options);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(index > 0, egui::Button::new("Earlier"))
                            .clicked()
                        {
                            edit = Some((index, Some(index - 1)));
                        }
                        if ui
                            .add_enabled(index + 1 < count, egui::Button::new("Later"))
                            .clicked()
                        {
                            edit = Some((index, Some(index + 1)));
                        }
                        if ui.small_button("Remove transition").clicked() {
                            edit = Some((index, None));
                        }
                    });
                });
            });
        }
        match edit {
            Some((from, Some(to))) => {
                self.graph.transitions.swap(from, to);
                self.transition_rows.rows.swap(from, to);
                self.transition_rows.reveal = Some(self.transition_rows.rows[to].id);
            }
            Some((index, None)) => self.remove_transition(index),
            None => {}
        }
        let next = self
            .graph
            .states
            .iter()
            .find(|state| state.name != self.graph.initial);
        if ui
            .add_enabled(next.is_some(), egui::Button::new("Add transition"))
            .on_disabled_hover_text("Add a second state to create a transition.")
            .clicked()
            && let Some(state) = next
        {
            self.add_transition(AnimationTransition {
                from: self.graph.initial.clone(),
                to: state.name.clone(),
                when: options.pressed(),
                also: Vec::new(),
                blend_seconds: 0.0,
            });
        }
    }
}

fn state_name<'a>(key: &'a str, states: &[AnimationState], names: &'a [String]) -> &'a str {
    let name = states
        .iter()
        .zip(names)
        .find(|(state, _)| state.name == key)
        .map_or(key, |(_, name)| name.as_str());
    if name.trim().is_empty() {
        "Unnamed state"
    } else {
        name
    }
}

fn header(
    ui: &mut egui::Ui,
    id: egui::Id,
    index: usize,
    from: &str,
    to: &str,
    open: bool,
) -> egui::Response {
    let position = format!("Transition {}", index + 1);
    let layout = |label: &str, width| {
        egui::WidgetText::from(label).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            width,
            egui::TextStyle::Button,
        )
    };
    let priority = layout(&position, f32::INFINITY);
    let connector = layout("to", f32::INFINITY);
    let indent = ui.spacing().indent;
    let spacing = ui.spacing().item_spacing.x;
    let width = ui.available_width();
    let endpoint_width =
        (width - indent - priority.size().x - connector.size().x - 3.0 * spacing).max(0.0) / 2.0;
    let from_text = layout(from, endpoint_width);
    let to_text = layout(to, endpoint_width);
    let (_, rect) = ui.allocate_space(egui::vec2(width, ui.spacing().interact_size.y));
    let response = ui.interact(rect, id, egui::Sense::click());
    let label = format!("{position} {from} to {to}");
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::CollapsingHeader, ui.is_enabled(), &label)
    });
    if ui.is_rect_visible(rect) {
        let (mut icon, _) = ui.spacing().icon_rectangles(rect);
        icon.set_center(egui::pos2(rect.left() + indent / 2.0, rect.center().y));
        let openness = if open ^ response.clicked() { 1.0 } else { 0.0 };
        egui::collapsing_header::paint_default_icon(
            ui,
            openness,
            &response.clone().with_new_rect(icon),
        );
        let color = ui.style().interact(&response).text_color();
        let painter = ui.painter().with_clip_rect(rect);
        let mut x = rect.left() + indent;
        for text in [priority, from_text, connector, to_text] {
            let size = text.size();
            painter.galley(egui::pos2(x, rect.center().y - size.y / 2.0), text, color);
            x += size.x + spacing;
        }
    }
    response.on_hover_text(label)
}

fn crossfade_field(
    ui: &mut egui::Ui,
    transition: &mut AnimationTransition,
    options: &ConditionOptions<'_>,
) {
    property_row(ui, "Crossfade", |ui, label| {
        ui.add_enabled(
            !options.controller.is_sprite(),
            egui::DragValue::new(&mut transition.blend_seconds)
                .range(0.0..=f32::MAX)
                .speed(0.01)
                .suffix(" s"),
        )
        .labelled_by(label)
        .on_disabled_hover_text("Sprite transitions switch clips immediately.");
    });
}
