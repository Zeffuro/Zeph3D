use std::collections::HashSet;

use eframe::egui;
use zeph_render::{GameplayItem, GameplayItems, MAX_GAMEPLAY_ITEMS, MAX_GAMEPLAY_TEXT_BYTES};

#[derive(Clone, Default)]
struct Draft {
    initial: GameplayItems,
    rows: Vec<GameplayItem>,
    error: Option<&'static str>,
}

enum RowEdit {
    Remove(usize),
    Swap(usize, usize),
}

pub(super) fn field(ui: &mut egui::Ui, items: &mut GameplayItems) -> egui::Response {
    let key = ui.next_auto_id().with("item-list-draft");
    let count = items.as_slice().len();
    let mut result = ui.menu_button(format!("Edit items ({count})"), |ui| {
        ui.set_width(475.0);
        let mut draft = ui
            .data_mut(|data| data.remove_temp::<Draft>(key))
            .filter(|draft| &draft.initial == items)
            .unwrap_or_else(|| Draft {
                initial: items.clone(),
                rows: items.as_slice().to_vec(),
                error: None,
            });
        ui.horizontal(|ui| {
            ui.add_sized([138.0, 18.0], egui::Label::new("Stable ID"));
            ui.label("Label");
        });
        let mut edit = None;
        let total = draft.rows.len();
        let row_height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().max_height(270.0).show_rows(
            ui,
            row_height,
            total,
            |ui, rows| {
                for index in rows {
                    ui.push_id(index, |ui| {
                        ui.horizontal(|ui| {
                            let item = &mut draft.rows[index];
                            ui.add(
                                egui::TextEdit::singleline(&mut item.id)
                                    .desired_width(132.0)
                                    .char_limit(MAX_GAMEPLAY_TEXT_BYTES)
                                    .hint_text("item-id"),
                            );
                            item.id.make_ascii_lowercase();
                            ui.add(
                                egui::TextEdit::singleline(&mut item.label)
                                    .desired_width(193.0)
                                    .char_limit(MAX_GAMEPLAY_TEXT_BYTES)
                                    .hint_text("Item label"),
                            );
                            if ui
                                .add_enabled(index > 0, egui::Button::new("↑"))
                                .on_hover_text("Move up")
                                .clicked()
                            {
                                edit = Some(RowEdit::Swap(index, index - 1));
                            }
                            if ui
                                .add_enabled(index + 1 < total, egui::Button::new("↓"))
                                .on_hover_text("Move down")
                                .clicked()
                            {
                                edit = Some(RowEdit::Swap(index, index + 1));
                            }
                            if ui.small_button("Remove").clicked() {
                                edit = Some(RowEdit::Remove(index));
                            }
                        });
                    });
                }
            },
        );
        match edit {
            Some(RowEdit::Remove(index)) => {
                draft.rows.remove(index);
            }
            Some(RowEdit::Swap(first, second)) => draft.rows.swap(first, second),
            None => {}
        }
        let add = ui
            .add_enabled(
                draft.rows.len() < MAX_GAMEPLAY_ITEMS,
                egui::Button::new("Add item"),
            )
            .clicked();
        if add {
            let used: HashSet<_> = draft.rows.iter().map(|item| item.id.as_str()).collect();
            if let Some(id) = (1..=MAX_GAMEPLAY_ITEMS)
                .map(|index| format!("item-{index}"))
                .find(|id| !used.contains(id.as_str()))
            {
                draft.rows.push(GameplayItem {
                    id,
                    label: "New item".into(),
                });
            }
        }
        if let Some(error) = draft.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let (use_items, cancel) = ui
            .horizontal(|ui| {
                (
                    ui.button("Use list").clicked(),
                    ui.button("Cancel").clicked(),
                )
            })
            .inner;
        if cancel {
            ui.close();
            return false;
        }
        if use_items {
            match GameplayItems::try_from(draft.rows.clone()) {
                Ok(value) => {
                    let changed = *items != value;
                    *items = value;
                    ui.close();
                    return changed;
                }
                Err(error) => draft.error = Some(error),
            }
        }
        ui.data_mut(|data| data.insert_temp(key, draft));
        false
    });
    if result.inner == Some(true) {
        result.response.mark_changed();
    }
    result.response
}
