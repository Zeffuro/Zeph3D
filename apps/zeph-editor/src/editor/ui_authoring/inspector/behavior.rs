use eframe::egui;
use zeph_asset::AssetId;
use zeph_input::{ActionMap, ActionName};
use zeph_render::{
    Project, SaveSlotAction, Scene, SceneUiAction, UiButtonAction, WidgetUiOperation,
};
use zeph_ui::{Choice, Document, Intent, Layer, ToggleSetting, Widget, WidgetId};

use crate::editor::workbench_inspector::{property_row, property_section};

use super::{WidgetInputs, layer_label};

mod action_list;
pub(in crate::editor::ui_authoring) use action_list::Draft as ActionListDraft;

pub(super) fn menu_shortcut(
    ui: &mut egui::Ui,
    map: &ActionMap,
    selected: &mut Option<Box<ActionName>>,
) {
    property_row(ui, "Menu shortcut", |ui, _| {
        let combo = egui::ComboBox::from_id_salt("menu-shortcut")
            .selected_text(selected.as_deref().map_or("None", ActionName::as_str))
            .truncate()
            .show_ui(ui, |ui| {
                let mut current = selected.as_deref().copied();
                ui.selectable_value(&mut current, None, "None");
                for &name in &map.named_actions {
                    ui.selectable_value(&mut current, Some(name), name.as_str());
                }
                if current != selected.as_deref().copied() {
                    *selected = current.map(Box::new);
                }
            });
        combo
            .response
            .on_hover_text("Choose a project action with a Menu binding in Project → Input Map.");
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "Widget behavior uses both its current scene and the available target scenes"
)]
pub(super) fn controls(
    ui: &mut egui::Ui,
    document: &Document,
    scene: &Scene,
    project: &Project,
    layer: Layer,
    widget: WidgetId,
    kind: &mut Widget,
    inputs: &mut WidgetInputs<'_>,
) {
    match kind {
        Widget::Button { intent } => {
            button_controls(ui, document, scene, project, layer, widget, intent, inputs);
        }
        Widget::Slider {
            min,
            max,
            step,
            value,
            ..
        } => {
            for (label, field, range) in [
                ("Minimum", &mut *min, 0.75..=1.5),
                ("Maximum", &mut *max, 0.75..=1.5),
                ("Step", step, 0.001..=0.75),
            ] {
                property_row(ui, label, |ui, _| {
                    inputs.number(ui, egui::DragValue::new(field).speed(0.005).range(range));
                });
            }
            if *min <= *max {
                *value = (*value).clamp(*min, *max);
            }
        }
        Widget::Toggle {
            setting: ToggleSetting::ControlHints,
        } => {
            property_row(ui, "Setting", |ui, _| ui.label("Control hints"));
        }
        Widget::Label
        | Widget::ShapedLabel { .. }
        | Widget::Image
        | Widget::Panel
        | Widget::Section { .. }
        | Widget::ChoiceList { .. }
        | Widget::ItemList { .. }
        | Widget::ProgressBar { .. }
        | Widget::TextEntry => {}
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Button actions can target other scenes, local document widgets or editor inputs"
)]
fn button_controls(
    ui: &mut egui::Ui,
    document: &Document,
    scene: &Scene,
    project: &Project,
    layer: Layer,
    widget: WidgetId,
    intent: &mut Intent,
    inputs: &mut WidgetInputs<'_>,
) {
    let options: &[Intent] = match layer {
        Layer::Hud => &[Intent::Pause],
        Layer::Pause => &[Intent::Resume, Intent::OpenSettings],
        Layer::Settings => &[
            Intent::AcceptSettings,
            Intent::CancelSettings,
            Intent::OpenConfirm,
        ],
        Layer::Confirm => &[Intent::Confirm, Intent::CancelConfirm],
        Layer::Named(_) => &[Intent::Back, Intent::OpenSettings],
    };
    let previous = intent.clone();
    let list_selected = inputs.action_list.is_some() || matches!(intent, Intent::ActionList { .. });
    let signal_selected = !list_selected
        && matches!(
            intent,
            Intent::HostAction { id } if matches!(UiButtonAction::from_id(id.as_str()), Some(UiButtonAction::Emit { .. }))
        );
    let label = if list_selected {
        "Action list".to_owned()
    } else if signal_selected && inputs.named_action.is_some() {
        "Emit UI signal".to_owned()
    } else {
        scene_action_label(intent, scene, &project.scenes).unwrap_or_else(|| intent_label(intent))
    };
    let mut new_signal = false;
    let mut new_list = false;
    let mut single_selected = false;
    property_row(ui, "Action", |ui, row| {
        egui::ComboBox::from_id_salt("ui-intent")
            .selected_text(&label)
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                for option in options {
                    single_selected |=
                        select_action(ui, intent, option.clone(), intent_label(option));
                }
                for page in document.named_pages().filter(|page| *page != layer) {
                    let option = Intent::OpenPage { page };
                    let label = intent_label(&option);
                    single_selected |= select_action(ui, intent, option, label);
                }
                if scene
                    .player_controls()
                    .is_some_and(|controls| controls.page == layer)
                {
                    for id in ["controls/capture", "controls/reset"] {
                        let id = AssetId::parse(id).expect("known controls action");
                        let label = host_action_label(&id);
                        single_selected |=
                            select_action(ui, intent, Intent::HostAction { id }, label);
                    }
                }
                let current = match &*intent {
                    Intent::HostAction { id } if !list_selected => Some(id),
                    _ => None,
                };
                match supported_actions(ui, scene, current, signal_selected) {
                    Some(ActionChoice::Host(id)) => {
                        *intent = Intent::HostAction { id };
                        single_selected = true;
                    }
                    Some(ActionChoice::Signal) => new_signal = !signal_selected,
                    None => {}
                }
                if scene.entities().is_some()
                    && ui.selectable_label(list_selected, "Action list").clicked()
                {
                    new_list = true;
                    ui.close_kind(egui::UiKind::Menu);
                }
                if matches!(layer, Layer::Pause | Layer::Named(_)) {
                    ui.separator();
                    if let Some(settings) = project.gameplay_saves() {
                        for (title, operation) in [("Save slot", "save"), ("Load slot", "load")] {
                            ui.menu_button(title, |ui| {
                                for slot in &settings.slots {
                                    if let Ok(id) =
                                        AssetId::parse(format!("save_slot/{operation}/{slot}"))
                                    {
                                        single_selected |= select_action(
                                            ui,
                                            intent,
                                            Intent::HostAction { id },
                                            slot,
                                        );
                                    }
                                }
                            });
                        }
                    }
                    let option = Intent::HostAction {
                        id: AssetId::parse("scene/quit").expect("known action ID"),
                    };
                    single_selected |= select_action(ui, intent, option, "Quit game");
                    for target in std::iter::once(scene)
                        .chain(project.scenes.iter().filter(|target| target.id != scene.id))
                    {
                        if let Ok(id) = AssetId::parse(format!("scene/start/{}", target.id)) {
                            let option = Intent::HostAction { id };
                            single_selected |= select_action(
                                ui,
                                intent,
                                option,
                                scene_target_label(scene, target),
                            );
                        }
                    }
                } else if let Some(id) = match layer {
                    Layer::Settings => Some("settings/apply"),
                    Layer::Confirm => Some("settings/keep"),
                    _ => None,
                } {
                    let selected = !list_selected
                        && matches!(intent, Intent::HostAction { id } if is_named_action(id));
                    if ui.selectable_label(selected, "Named action").clicked() {
                        single_selected = true;
                        if !selected {
                            *intent = Intent::HostAction {
                                id: AssetId::parse(id).expect("known action ID"),
                            };
                        }
                        ui.close_kind(egui::UiKind::Menu);
                    }
                }
            })
            .response
            .labelled_by(row)
            .on_hover_text(&label);
    });
    if matches!(intent, Intent::OpenSettings)
        && !document
            .nodes
            .iter()
            .any(|node| node.parent.is_none() && node.layer == Some(Layer::Settings))
    {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "The Settings page has no widgets.",
        );
    }
    if new_signal {
        *inputs.action_list = None;
        *intent = Intent::HostAction {
            id: UiButtonAction::signal_id("activate").expect("valid signal name"),
        };
        *inputs.named_action = Some(String::new());
    } else if single_selected {
        *inputs.action_list = None;
        if *intent != previous || list_selected {
            *inputs.named_action = None;
        }
    } else if list_selected || new_list {
        let mut list = inputs
            .action_list
            .take()
            .unwrap_or_else(|| ActionListDraft::from_intent(intent, inputs.named_action.take()));
        list.show(ui, scene, widget, inputs);
        if let Some(actions) = list.actions() {
            *intent = Intent::ActionList { actions };
        }
        *inputs.action_list = Some(list);
        return;
    }
    let Intent::HostAction { id } = intent else {
        *inputs.named_action = None;
        return;
    };
    edit_action_name(ui, widget, id, inputs, new_signal);
}

enum ActionChoice {
    Host(AssetId),
    Signal,
}

fn supported_actions(
    ui: &mut egui::Ui,
    scene: &Scene,
    current: Option<&AssetId>,
    signal: bool,
) -> Option<ActionChoice> {
    let mut chosen = None;
    for (id, _) in scene.gameplay_ui_actions() {
        if let Ok(id) = AssetId::parse(id.to_owned())
            && ui
                .selectable_label(current == Some(&id), host_action_label(&id))
                .clicked()
        {
            chosen = Some(ActionChoice::Host(id));
        }
    }
    if scene.entities().is_some() {
        ui.separator();
        if ui.selectable_label(signal, "Emit UI signal").clicked() {
            chosen = Some(ActionChoice::Signal);
        }
        if let Some(id) = widget_actions(ui, scene, current) {
            chosen = Some(ActionChoice::Host(id));
        }
    }
    if chosen.is_some() {
        ui.close_kind(egui::UiKind::Menu);
    }
    chosen
}

fn widget_actions(ui: &mut egui::Ui, scene: &Scene, current: Option<&AssetId>) -> Option<AssetId> {
    let mut chosen = None;
    egui::CollapsingHeader::new("Widget operations").show(ui, |ui| {
        if scene.script_widgets().next().is_none() {
            ui.weak("Set a Script name on a widget to target it.");
            return;
        }
        for operation in WidgetUiOperation::ALL {
            egui::CollapsingHeader::new(operation.label()).show(ui, |ui| {
                for (target, _) in scene.script_widgets() {
                    if let Ok(id) = operation.action_id(target)
                        && ui
                            .push_id(target, |ui| {
                                ui.selectable_label(current == Some(&id), target)
                            })
                            .inner
                            .clicked()
                    {
                        chosen = Some(id);
                    }
                }
            });
        }
    });
    chosen
}

fn select_action<'a>(
    ui: &mut egui::Ui,
    current: &mut Intent,
    option: Intent,
    label: impl egui::IntoAtoms<'a>,
) -> bool {
    let clicked = ui.selectable_value(current, option, label).clicked();
    if clicked {
        ui.close_kind(egui::UiKind::Menu);
    }
    clicked
}

fn is_named_action(id: &AssetId) -> bool {
    let id = id.as_str();
    !id.starts_with("gameplay/")
        && SceneUiAction::from_id(id).is_none()
        && SaveSlotAction::from_id(id).is_none()
        && UiButtonAction::from_id(id).is_none()
}

fn edit_action_name(
    ui: &mut egui::Ui,
    widget: WidgetId,
    id: &mut AssetId,
    inputs: &mut WidgetInputs<'_>,
    new_signal: bool,
) {
    let signal = matches!(
        UiButtonAction::from_id(id.as_str()),
        Some(UiButtonAction::Emit { .. })
    );
    let (label, saved) = match UiButtonAction::from_id(id.as_str()) {
        Some(UiButtonAction::Emit { name }) => ("Signal name", name),
        None if is_named_action(id) => ("Action ID", id.as_str()),
        _ => {
            *inputs.named_action = None;
            return;
        }
    };
    let mut text = inputs
        .named_action
        .take()
        .unwrap_or_else(|| saved.to_owned());
    let response = property_row(ui, label, |ui, row| {
        let field = if signal {
            "signal-name"
        } else {
            "named-action"
        };
        let edit_id = ui.make_persistent_id((field, widget));
        let mut edit = egui::TextEdit::singleline(&mut text).id(edit_id);
        if signal {
            edit = edit.hint_text("e.g. inventory-open").char_limit(128);
        }
        let mut response = ui.add(edit).labelled_by(row);
        if signal {
            response = response.on_hover_text(
                "Start with a lowercase letter. Use up to 64 lowercase letters, digits, hyphens or underscores.",
            );
        }
        if new_signal {
            response.request_focus();
        }
        inputs.track(&response);
        response
    });
    let parsed = if signal {
        UiButtonAction::signal_id(&text)
    } else {
        AssetId::parse(&text)
    };
    match parsed {
        Ok(action) => *id = action,
        Err(error) => {
            if !signal || !text.is_empty() || !response.has_focus() {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
            *inputs.named_action = Some(text);
        }
    }
}

fn scene_target_label(current: &Scene, target: &Scene) -> String {
    if current.id == target.id {
        "Restart scene".into()
    } else {
        format!("Start {} ({})", target.title, target.id)
    }
}

fn scene_action_label(intent: &Intent, current: &Scene, scenes: &[Scene]) -> Option<String> {
    let Intent::HostAction { id } = intent else {
        return None;
    };
    match SceneUiAction::from_id(id.as_str())? {
        SceneUiAction::Quit => Some("Quit game".into()),
        SceneUiAction::Start(target) => scenes
            .iter()
            .find(|scene| scene.id == target)
            .map(|scene| scene_target_label(current, scene)),
    }
}

pub(super) fn choices(
    ui: &mut egui::Ui,
    rows: &mut u8,
    choices: &mut Vec<Choice>,
    inputs: &mut WidgetInputs<'_>,
    searching: bool,
) {
    property_row(ui, "Visible rows", |ui, _| {
        inputs.number(
            ui,
            egui::DragValue::new(rows).range(1..=zeph_ui::MAX_VISIBLE_CHOICES),
        );
    });
    property_section(ui, "Scale presets", true, searching, |ui| {
        let count = choices.len();
        let mut remove = None;
        let mut swap = None;
        for (index, choice) in choices.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal_wrapped(|ui| {
                    inputs.track(
                        &ui.add(egui::TextEdit::singleline(&mut choice.label).desired_width(95.0)),
                    );
                    inputs.number(
                        ui,
                        egui::DragValue::new(&mut choice.value)
                            .speed(0.005)
                            .range(0.75..=1.5),
                    );
                    if ui.add_enabled(index > 0, egui::Button::new("↑")).clicked() {
                        swap = Some((index, index - 1));
                    }
                    if ui
                        .add_enabled(index + 1 < count, egui::Button::new("↓"))
                        .clicked()
                    {
                        swap = Some((index, index + 1));
                    }
                    if ui
                        .add_enabled(count > 1, egui::Button::new("Remove"))
                        .clicked()
                    {
                        remove = Some(index);
                    }
                });
            });
        }
        if let Some(index) = remove {
            choices.remove(index);
        } else if let Some((from, to)) = swap {
            choices.swap(from, to);
        }
        if ui
            .add_enabled(
                choices.len() < zeph_ui::MAX_CHOICES,
                egui::Button::new("Add preset"),
            )
            .clicked()
            && let Some(value) = (750..=1500)
                .step_by(5)
                .map(|value| value as f32 / 1000.0)
                .find(|value| choices.iter().all(|choice| choice.value != *value))
        {
            choices.push(Choice {
                label: format!("{:.1}%", value * 100.0),
                value,
            });
        }
    });
}

fn intent_label(intent: &Intent) -> String {
    match intent {
        Intent::Pause => "Pause",
        Intent::Resume => "Resume",
        Intent::OpenSettings => "Open settings",
        Intent::AcceptSettings => "Apply settings",
        Intent::CancelSettings => "Cancel settings",
        Intent::OpenConfirm => "Open confirmation",
        Intent::Confirm => "Confirm",
        Intent::CancelConfirm => "Cancel confirmation",
        Intent::OpenPage { page } => return format!("Open {}", layer_label(*page)),
        Intent::Back => "Back",
        Intent::HostAction { id } => return host_action_label(id),
        Intent::ActionList { .. } => "Action list",
        Intent::SetSetting { .. } => "Set scale",
        Intent::SetToggle { .. } => "Set toggle",
    }
    .into()
}

fn host_action_label(id: &AssetId) -> String {
    match id.as_str() {
        "controls/capture" => return "Change binding".into(),
        "controls/reset" => return "Restore default bindings".into(),
        _ => {}
    }
    if let Some(action) = SaveSlotAction::from_id(id.as_str()) {
        return match action {
            SaveSlotAction::Save(slot) => format!("Save slot / {slot}"),
            SaveSlotAction::Load(slot) => format!("Load slot / {slot}"),
        };
    }
    match UiButtonAction::from_id(id.as_str()) {
        Some(UiButtonAction::Widget { target, operation }) => {
            return format!("{} / {target}", operation.label());
        }
        Some(UiButtonAction::Emit { name }) => return format!("Emit UI signal / {name}"),
        None => {}
    }
    id.as_str().strip_prefix("gameplay/").map_or_else(
        || "Named action".into(),
        |name| format!("Gameplay / {name}"),
    )
}
