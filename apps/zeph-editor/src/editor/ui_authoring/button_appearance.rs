use eframe::egui;
use zeph_render::editing::RuntimeUiEdit;
use zeph_ui::{ButtonAppearance, ButtonFills, ButtonFrame, Document, MAX_BUTTON_APPEARANCES, Node};

use crate::editor::{
    assets::{AssetBrowser, AssetPicker},
    workbench_inspector::property_row,
};

use super::{button_appearance_audio, inspector::Sections};

pub(super) fn section(
    ui: &mut egui::Ui,
    sections: &mut Sections<'_>,
    document: &Document,
    node: &mut Node,
    sound_pickers: &mut [AssetPicker; 3],
    assets: &AssetBrowser,
) -> Option<RuntimeUiEdit> {
    sections
        .show(
            ui,
            "Button appearance",
            true,
            &[
                "appearance",
                "style",
                "normal fill",
                "hover fill",
                "focus fill",
                "pressed fill",
                "disabled fill",
                "frame color",
                "frame width",
                "hover sound",
                "focus sound",
                "activation sound",
            ],
            |ui| {
                let visual = controls(ui, document, node);
                let audio =
                    button_appearance_audio::controls(ui, document, node, sound_pickers, assets);
                visual.or(audio)
            },
        )
        .flatten()
}

fn controls(ui: &mut egui::Ui, document: &Document, node: &mut Node) -> Option<RuntimeUiEdit> {
    let cancel = ui.input(|input| input.key_pressed(egui::Key::Escape));
    let selected = node.button_appearance.clone();
    let local = node.button_fills.is_some();
    property_row(ui, "Appearance", |ui, row| {
        egui::ComboBox::from_id_salt("button-appearance")
            .selected_text(selected.as_deref().unwrap_or(if local {
                "Local fills"
            } else {
                "Default button"
            }))
            .truncate()
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(selected.is_none() && !local, "Default button")
                    .clicked()
                {
                    node.button_appearance = None;
                    node.button_fills = None;
                }
                if let Some(name) = selected.as_deref()
                    && let Some(appearance) = document.button_appearances.get(name)
                    && ui.selectable_label(false, "Make fills local").clicked()
                {
                    node.button_appearance = None;
                    node.button_fills = Some(Box::new(appearance.fills));
                }
                for name in document.button_appearances.keys() {
                    if ui
                        .selectable_label(selected.as_deref() == Some(name), name)
                        .clicked()
                    {
                        node.button_appearance = Some(name.clone().into_boxed_str());
                        node.button_fills = None;
                    }
                }
            })
            .response
            .labelled_by(row)
            .on_hover_text("Changes to a named appearance update every button using it.");
    });
    if node.button_appearance.is_none()
        && document.button_appearances.len() < MAX_BUTTON_APPEARANCES
        && let Some(edit) = create(ui, document, node)
    {
        return Some(edit);
    }

    let original = *document.button_fills(node)?;
    let name = node.button_appearance.as_deref();
    let id = ui.make_persistent_id(("button-fills", name));
    let mut draft = ui
        .data(|data| data.get_temp::<(ButtonFills, ButtonFills)>(id))
        .filter(|(saved, _)| *saved == original)
        .map_or(original, |(_, draft)| draft);
    let mut choosing_color = false;
    for (label, color) in [
        ("Normal fill", &mut draft.normal),
        ("Hover fill", &mut draft.hover),
        ("Focus fill", &mut draft.focus),
        ("Pressed fill", &mut draft.pressed),
        ("Disabled fill", &mut draft.disabled),
        ("Frame color", &mut draft.frame.color),
    ] {
        property_row(ui, label, |ui, row| {
            let popup = ui.auto_id_with("popup");
            let mut picked = *color;
            if ui
                .color_edit_button_rgb(&mut picked)
                .labelled_by(row)
                .changed()
            {
                *color = picked;
            }
            choosing_color |= egui::Popup::is_id_open(ui.ctx(), popup);
        });
    }
    let width = property_row(ui, "Frame width", |ui, row| {
        let value = egui::DragValue::new(&mut draft.frame.width)
            .range(ButtonFrame::WIDTH_RANGE)
            .speed(0.1)
            .suffix(" px");
        let id = ui.next_auto_id();
        let value = if ui.memory(|memory| memory.has_focus(id)) {
            value.custom_formatter(|value, _| (value as f32).to_string())
        } else {
            value
        };
        ui.add(value).labelled_by(row)
    });
    let active = width.dragged() || width.has_focus() || choosing_color;
    if cancel {
        draft = original;
    }
    if active {
        ui.data_mut(|data| data.insert_temp(id, (original, draft)));
        return None;
    }
    ui.data_mut(|data| data.remove::<(ButtonFills, ButtonFills)>(id));
    (draft != original).then(|| match name {
        Some(name) => RuntimeUiEdit::SetButtonFills {
            name: name.into(),
            fills: Box::new(draft),
        },
        None => RuntimeUiEdit::SetWidget {
            node: Node {
                button_fills: Some(Box::new(draft)),
                ..node.clone()
            },
        },
    })
}

fn create(ui: &mut egui::Ui, document: &Document, node: &Node) -> Option<RuntimeUiEdit> {
    let id = ui.make_persistent_id("new-button-appearance-name");
    let response = ui.button("Create appearance…");
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let mut name = ui.data_mut(|data| data.get_temp::<String>(id).unwrap_or_default());
            let label = ui.label("Appearance ID");
            let edit = ui
                .add(
                    egui::TextEdit::singleline(&mut name)
                        .hint_text("e.g. main-menu")
                        .char_limit(48),
                )
                .labelled_by(label.id);
            if response.clicked() {
                edit.request_focus();
            }
            if edit.changed() {
                name.make_ascii_lowercase();
            }
            let problem = ButtonAppearance::validate_name(&name)
                .err()
                .map(|error| error.to_string())
                .or_else(|| {
                    document
                        .button_appearances
                        .contains_key(&name)
                        .then(|| "An appearance with this name already exists.".into())
                });
            let create = ui.add_enabled(problem.is_none(), egui::Button::new("Create and link"));
            let enter = edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if create.clicked() || enter && problem.is_none() {
                ui.data_mut(|data| data.remove::<String>(id));
                ui.close();
                return Some(RuntimeUiEdit::CreateButtonAppearance {
                    name,
                    widget: node.id,
                });
            }
            if !name.is_empty()
                && let Some(message) = problem
            {
                ui.colored_label(ui.visuals().error_fg_color, message);
            }
            ui.data_mut(|data| data.insert_temp(id, name));
            None
        })
        .and_then(|response| response.inner)
}
