use std::collections::HashSet;

use eframe::egui::{self, containers::menu};
use zeph_asset::AssetId;
use zeph_render::{GameplayItem, GameplayItems, MAX_GAMEPLAY_ITEMS, MAX_GAMEPLAY_TEXT_BYTES};

use crate::editor::assets::{AssetBrowser, AssetPicker};

#[derive(Clone, Default)]
struct Draft {
    initial: GameplayItems,
    rows: Vec<GameplayItem>,
    error: Option<&'static str>,
    icon_picker: Option<(usize, AssetPicker)>,
}

enum RowEdit {
    Remove(usize),
    Swap(usize, usize),
}

pub(super) fn field(
    ui: &mut egui::Ui,
    items: &mut GameplayItems,
    assets: Option<&AssetBrowser>,
) -> egui::Response {
    let key = ui.next_auto_id().with("item-list-draft");
    let count = items.as_slice().len();
    let title = format!("Edit items ({count})");
    let contents = |ui: &mut egui::Ui| {
        ui.set_width(640.0);
        let mut draft = ui
            .data_mut(|data| data.remove_temp::<Draft>(key))
            .filter(|draft| &draft.initial == items)
            .unwrap_or_else(|| Draft {
                initial: items.clone(),
                rows: items.as_slice().to_vec(),
                ..Draft::default()
            });
        if let Some(assets) = assets
            && draft.icon_picker.is_some()
        {
            choose_icon(ui, &mut draft, assets);
            ui.data_mut(|data| data.insert_temp(key, draft));
            return false;
        }
        ui.horizontal(|ui| {
            ui.add_sized([138.0, 18.0], egui::Label::new("Stable ID"));
            ui.add_sized([202.0, 18.0], egui::Label::new("Label"));
            ui.label("Icon");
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
                            if icon_field(ui, &mut item.icon, assets.is_some()) {
                                draft.icon_picker = Some((index, AssetPicker::default()));
                            }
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
                draft.icon_picker = None;
            }
            Some(RowEdit::Swap(first, second)) => {
                draft.rows.swap(first, second);
                draft.icon_picker = None;
            }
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
                    icon: None,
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
    };
    let config =
        menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let (mut response, result) = if menu::is_in_menu(ui) {
        menu::SubMenuButton::new(title)
            .config(config)
            .ui(ui, contents)
    } else {
        menu::MenuButton::new(title).config(config).ui(ui, contents)
    };
    if result.is_some_and(|result| result.inner) {
        response.mark_changed();
    }
    response
}

fn icon_field(ui: &mut egui::Ui, icon: &mut Option<String>, can_choose: bool) -> bool {
    if !can_choose {
        let mut id = icon.as_deref().unwrap_or_default().to_owned();
        if ui
            .add(
                egui::TextEdit::singleline(&mut id)
                    .desired_width(146.0)
                    .char_limit(255)
                    .hint_text("texture/…"),
            )
            .changed()
        {
            *icon = (!id.is_empty()).then_some(id);
        }
        return false;
    }
    let label = icon.as_deref().unwrap_or("No icon");
    ui.add_sized(
        [146.0, ui.spacing().interact_size.y],
        egui::Button::new(label).truncate(),
    )
    .on_hover_text(icon.as_deref().unwrap_or("Choose a texture from Assets"))
    .clicked()
}

fn choose_icon(ui: &mut egui::Ui, draft: &mut Draft, assets: &AssetBrowser) {
    let Some((index, picker)) = &mut draft.icon_picker else {
        return;
    };
    let item = &mut draft.rows[*index];
    let active = item
        .icon
        .as_ref()
        .and_then(|id| AssetId::parse(id.clone()).ok());
    ui.label(format!("Icon for {}", item.id));
    let (back, clear) = ui
        .horizontal(|ui| {
            (
                ui.button("Back to items").clicked(),
                ui.button("No icon").clicked(),
            )
        })
        .inner;
    let selected = picker.select(ui, assets.textures(), active.as_ref(), "textures");
    if clear {
        item.icon = None;
    } else if let Some(texture) = &selected {
        item.icon = Some(texture.as_str().to_owned());
    }
    if back || clear || selected.is_some() {
        draft.icon_picker = None;
    }
}
