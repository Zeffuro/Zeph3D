use std::collections::BTreeMap;

use eframe::egui;
use zeph_render::{CatalogDialogue, CatalogItem};

use super::{choice_label, matches_terms};

#[derive(Clone, Copy)]
pub(super) enum Targets<'a> {
    Items(&'a BTreeMap<String, CatalogItem>),
    Dialogue(&'a BTreeMap<String, CatalogDialogue>),
}

struct Choice<'a> {
    id: &'a str,
    name: &'a str,
    text: Option<&'a str>,
}

impl<'a> Targets<'a> {
    fn name(self, id: &str) -> Option<&'a str> {
        match self {
            Self::Items(items) => items.get(id).map(|item| item.name.as_str()),
            Self::Dialogue(dialogues) => dialogues.get(id).map(|line| line.speaker.as_str()),
        }
    }

    fn matches(self, query: &[&str]) -> Vec<Choice<'a>> {
        let matches =
            |choice: &Choice<'_>| matches_terms(choice.id, choice.name, choice.text, query);
        match self {
            Self::Items(items) => items
                .iter()
                .map(|(id, item)| Choice {
                    id,
                    name: &item.name,
                    text: None,
                })
                .filter(matches)
                .collect(),
            Self::Dialogue(dialogues) => dialogues
                .iter()
                .map(|(id, line)| Choice {
                    id,
                    name: &line.speaker,
                    text: Some(&line.text),
                })
                .filter(matches)
                .collect(),
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Items(_) => "Search item names or IDs",
            Self::Dialogue(_) => "Search dialogue, speakers or IDs",
        }
    }
}

pub(super) fn reference(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<String>,
    targets: Targets<'_>,
) {
    reference_picker(ui, label, value, targets, true);
}

pub(super) fn reference_picker(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<String>,
    targets: Targets<'_>,
    optional: bool,
) {
    let caption = match value.as_deref() {
        None if optional => "None".into(),
        None => "Choose dialogue".into(),
        Some(id) => targets.name(id).map_or_else(
            || format!("{id} (unavailable)"),
            |name| choice_label(id, name),
        ),
    };
    let enabled = ui.is_enabled();
    let label_response = ui.label(label);
    let salt = ("catalog-reference", label);
    let picker_id = ui.make_persistent_id(egui::IdSalt::new(salt));
    let opening = !egui::ComboBox::is_open(ui.ctx(), picker_id);
    egui::ComboBox::from_id_salt(salt)
        .selected_text(&caption)
        .width(ui.available_width().min(300.0))
        .height(224.0)
        .truncate()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            if !enabled {
                ui.close();
                return;
            }
            choose_reference(ui, value, targets, optional, picker_id, opening);
        })
        .response
        .labelled_by(label_response.id)
        .on_hover_text(caption);
}

#[derive(Clone)]
struct Search {
    picker: egui::Id,
    query: String,
}

fn choose_reference(
    ui: &mut egui::Ui,
    value: &mut Option<String>,
    targets: Targets<'_>,
    optional: bool,
    picker_id: egui::Id,
    opening: bool,
) {
    let search_id = egui::Id::new("catalog-reference-search");
    let mut query = if opening {
        String::new()
    } else {
        ui.ctx()
            .data(|data| data.get_temp::<Search>(search_id))
            .filter(|search| search.picker == picker_id)
            .map_or_else(String::new, |search| search.query)
    };
    let search = ui.add(
        egui::TextEdit::singleline(&mut query)
            .hint_text(targets.hint())
            .desired_width(ui.available_width())
            .char_limit(128)
            .return_key(None),
    );
    if opening {
        search.request_focus();
    }
    if opening || search.changed() {
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                search_id,
                Search {
                    picker: picker_id,
                    query: query.clone(),
                },
            );
        });
    }
    if optional && ui.selectable_label(value.is_none(), "None").clicked() {
        *value = None;
        ui.close();
        return;
    }

    let query = query.to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let matches = targets.matches(&terms);
    let enter = search.has_focus()
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let Some(first) = matches.first() else {
        ui.weak(if terms.is_empty() {
            "No targets available"
        } else {
            "No matching targets"
        });
        return;
    };
    let mut selection = (enter && !terms.is_empty()).then_some(first.id);
    let row_height = ui.spacing().interact_size.y;
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("catalog-reference-results")
        .max_height(160.0);
    if opening || search.changed() {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    scroll.show_rows(ui, row_height, matches.len(), |ui, range| {
        for choice in &matches[range] {
            let label = choice_label(choice.id, choice.name);
            let active = value.as_deref() == Some(choice.id);
            let row = ui.push_id(choice.id, |ui| {
                ui.add_sized(
                    [ui.available_width(), row_height],
                    egui::Button::selectable(active, &label).truncate(),
                )
            });
            if row
                .inner
                .on_hover_ui(|ui| {
                    ui.label(label);
                    if let Some(text) = choice.text {
                        ui.label(text);
                    }
                })
                .clicked()
            {
                selection = Some(choice.id);
            }
        }
    });
    if let Some(id) = selection {
        *value = Some(id.to_owned());
        ui.close();
    }
}

#[cfg(test)]
mod tests;
