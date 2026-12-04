use std::borrow::Cow;

use eframe::egui;

use crate::editor::{
    keymap::{consume_plain_enter_press, consume_plain_key},
    workbench_inspector::property_row,
};

pub(in crate::editor) struct Choice<'a, T> {
    value: T,
    caption: Cow<'a, str>,
    selected: bool,
    pub hover: Option<&'a str>,
}

impl<'a, T> Choice<'a, T> {
    pub(in crate::editor) fn new(
        value: T,
        caption: impl Into<Cow<'a, str>>,
        selected: bool,
    ) -> Self {
        Self {
            value,
            caption: caption.into(),
            selected,
            hover: None,
        }
    }
}

#[derive(Clone, Default)]
struct Search {
    text: String,
    active: usize,
}

pub(in crate::editor) fn show<'a, T: Copy>(
    ui: &mut egui::Ui,
    title: &str,
    selected_text: &str,
    choices: impl Iterator<Item = Choice<'a, T>>,
) -> Option<T> {
    property_row(ui, title, |ui, label| {
        let salt = "clip-picker";
        let id = ui.make_persistent_id(egui::IdSalt::new(salt));
        let opening = !egui::ComboBox::is_open(ui.ctx(), id);
        let choice = egui::ComboBox::from_id_salt(salt)
            .width(ui.available_width())
            .height(f32::INFINITY)
            .selected_text(selected_text)
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| results(ui, id, opening, choices));
        let picked = choice.inner.flatten();
        let button = choice.response.labelled_by(label);
        if picked.is_some() {
            button.request_focus();
        }
        picked
    })
}

fn results<'a, T: Copy>(
    ui: &mut egui::Ui,
    id: egui::Id,
    opening: bool,
    choices: impl Iterator<Item = Choice<'a, T>>,
) -> Option<T> {
    let search_id = id.with("search");
    let mut search = if opening {
        Search::default()
    } else {
        ui.data_mut(|data| data.remove_temp::<Search>(search_id))
            .unwrap_or_default()
    };
    let focused = !opening && ui.memory(|memory| memory.has_focus(search_id));
    let (up, down) = if focused {
        ui.input_mut(|input| {
            (
                consume_plain_key(&mut input.events, egui::Key::ArrowUp),
                consume_plain_key(&mut input.events, egui::Key::ArrowDown),
            )
        })
    } else {
        (false, false)
    };
    let field = ui.add(
        egui::TextEdit::singleline(&mut search.text)
            .id(search_id)
            .hint_text("Find clip")
            .return_key(None)
            .desired_width(ui.available_width()),
    );
    if opening {
        field.request_focus();
    }
    let reset = opening || field.changed();
    if reset {
        search.active = 0;
    }
    let query = search.text.trim().to_lowercase();
    let matches: Vec<_> = choices
        .enumerate()
        .filter(|(_, choice)| query.is_empty() || choice.caption.to_lowercase().contains(&query))
        .collect();
    search.active = (search.active + usize::from(down))
        .saturating_sub(usize::from(up))
        .min(matches.len().saturating_sub(1));
    let mut picked = None;
    if focused && ui.input_mut(|input| consume_plain_enter_press(&mut input.events)) {
        picked = matches.get(search.active).map(|(_, choice)| choice.value);
    }
    if matches.is_empty() {
        ui.weak(if query.is_empty() {
            "No compatible choices"
        } else {
            "No matching clips"
        });
    } else {
        let height = (ui.ctx().content_rect().height() * 0.45).min(180.0);
        let mut scroll = egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true]);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show(ui, |ui| {
            for (index, (id, choice)) in matches.into_iter().enumerate() {
                let active = field.has_focus() && index == search.active;
                let row = ui
                    .push_id(id, |ui| {
                        ui.add_sized(
                            [ui.available_width(), ui.spacing().interact_size.y],
                            egui::Button::selectable(
                                active || choice.selected,
                                choice.caption.as_ref(),
                            )
                            .truncate(),
                        )
                    })
                    .inner;
                let row = if let Some(hover) = choice.hover {
                    row.on_hover_text(hover)
                } else {
                    row.on_hover_text(choice.caption.as_ref())
                };
                if active && (up || down) {
                    row.scroll_to_me(None);
                }
                if row.clicked() {
                    picked = Some(choice.value);
                }
            }
        });
    }
    if picked.is_some() {
        ui.close();
    }
    ui.data_mut(|data| data.insert_temp(search_id, search));
    picked
}
