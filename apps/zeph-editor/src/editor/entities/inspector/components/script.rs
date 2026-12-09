use std::cell::Cell;

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    Entity,
    components::{ComponentRecord, ComponentValue, LUAU_SCRIPT_ID, WASM_SCRIPT_ID},
};

use super::{InspectorEdit, SelectionView};

pub(super) fn source(selection: &SelectionView<'_>, component: &str) -> Option<AssetId> {
    if selection.entities.len() != 1 {
        return None;
    }
    let source = source_reference(selection.active.components.get(component)?)?;
    AssetId::parse(&source).ok()
}

pub(super) fn declared_source(
    selection: &SelectionView<'_>,
    component: &str,
) -> Result<Option<AssetId>, &'static str> {
    if selection.entities.len() == 1 {
        return Ok(source(selection, component));
    }
    let active = selection
        .active
        .components
        .get(component)
        .and_then(source_reference);
    for entity in &selection.entities {
        let Some(record) = entity.components.get(component) else {
            return Err("Attach the script to every selected entity to edit its properties.");
        };
        if record.descriptor().is_none() {
            return Err("Select entities with a supported version of the script component.");
        }
        if source_reference(record) != active {
            return Err("Select entities that use the same script source to edit its properties.");
        }
    }
    Ok(active.and_then(|id| AssetId::parse(&id).ok()))
}

fn source_reference(record: &ComponentRecord) -> Option<String> {
    match record.field(record.field_descriptor("source")?) {
        ComponentValue::Reference(source) => Some(source),
        _ => None,
    }
}

fn enabled(record: &ComponentRecord) -> bool {
    record
        .field_descriptor("enabled")
        .is_some_and(|field| record.field(field) == ComponentValue::Bool(true))
}

fn conflict(
    selection: &SelectionView<'_>,
    component: &str,
    would_activate: impl Fn(Option<&ComponentRecord>) -> bool,
) -> Option<&'static str> {
    let (other, reason) = match component {
        LUAU_SCRIPT_ID => (WASM_SCRIPT_ID, "Disable or remove Rust Script first."),
        WASM_SCRIPT_ID => (LUAU_SCRIPT_ID, "Disable or remove Luau Script first."),
        _ => return None,
    };
    let has_driver = |entity: &&Entity| {
        entity
            .components
            .get(other)
            .is_some_and(|record| enabled(record) && source_reference(record).is_some())
            && would_activate(entity.components.get(component))
    };
    selection.entities.iter().any(has_driver).then_some(reason)
}

pub(super) fn add_conflict(selection: &SelectionView<'_>, component: &str) -> Option<&'static str> {
    conflict(selection, component, |record| record.is_none())
}

pub(super) fn assignment_conflict(
    selection: &SelectionView<'_>,
    component: &str,
) -> Option<&'static str> {
    conflict(selection, component, |record| record.is_some_and(enabled))
}

pub(super) fn activation_conflict(
    selection: &SelectionView<'_>,
    component: &str,
) -> Option<&'static str> {
    conflict(selection, component, |record| {
        record.and_then(source_reference).is_some()
    })
}

pub(super) fn section(
    ui: &mut egui::Ui,
    title: &str,
    searching: bool,
    fault: Option<&str>,
    mut contents: impl FnMut(&mut egui::Ui, bool) -> Option<InspectorEdit>,
) -> Option<InspectorEdit> {
    let toggle = Cell::new(false);
    if searching {
        return ui
            .push_id(("property-result", title), |ui| {
                let (_, edit) = ui
                    .horizontal(|ui| header(ui, title, false, fault, |ui| contents(ui, true)))
                    .inner;
                let body = contents(ui, false);
                edit.or(body)
            })
            .inner;
    }

    let id = ui.make_persistent_id(title);
    let mut collapsing =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
            .show_header(ui, |ui| {
                let (clicked, edit) = header(ui, title, true, fault, |ui| contents(ui, true));
                toggle.set(clicked);
                edit
            });
    if toggle.get() {
        collapsing.toggle();
    }
    let (_, header, body) = collapsing.body(|ui| contents(ui, false));
    header.inner.or_else(|| body.and_then(|body| body.inner))
}

fn header(
    ui: &mut egui::Ui,
    title: &str,
    collapsible: bool,
    fault: Option<&str>,
    actions: impl FnOnce(&mut egui::Ui) -> Option<InspectorEdit>,
) -> (bool, Option<InspectorEdit>) {
    let label = egui::Label::new(egui::RichText::new(title).strong()).truncate();
    let label = if collapsible {
        label.sense(egui::Sense::click())
    } else {
        label
    };
    let clicked = ui.add(label).clicked();
    if let Some(fault) = fault {
        ui.colored_label(ui.visuals().error_fg_color, "Fault")
            .on_hover_text(fault)
            .on_disabled_hover_text(fault);
    }
    let edit = ui
        .with_layout(egui::Layout::right_to_left(egui::Align::Center), actions)
        .inner;
    (clicked, edit)
}

pub(super) struct Actions<'a> {
    pub(super) source: Option<&'a AssetId>,
    pub(super) editable: bool,
    pub(super) create: bool,
    pub(super) create_conflict: Option<&'static str>,
    pub(super) rust: bool,
}

pub(super) fn actions(
    ui: &mut egui::Ui,
    name: &mut String,
    actions: Actions<'_>,
) -> Option<InspectorEdit> {
    let source = actions.source?;
    let response = icon_button(ui, actions.editable, Icon::More, "Script component actions");
    let popup = egui::Popup::from_toggle_button_response(&response);
    let id = popup.get_id();
    if !response.enabled() {
        egui::Popup::close_id(ui.ctx(), id);
        return None;
    }
    let opening = response.clicked() && !popup.is_open();
    let create_id = id.with("create");
    if opening {
        ui.data_mut(|data| data.remove::<bool>(create_id));
    }
    popup
        .gap(4.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let labels = creation_labels(actions.rust);
            if actions.create {
                let creating = ui
                    .data(|data| data.get_temp::<bool>(create_id))
                    .unwrap_or(false);
                let create = if let Some(reason) = actions.create_conflict {
                    ui.add_enabled(false, egui::Button::new(labels.label))
                        .on_disabled_hover_text(reason);
                    false
                } else {
                    creating || ui.button(labels.label).clicked()
                };
                if create {
                    if !creating {
                        name.clear();
                        ui.data_mut(|data| data.insert_temp(create_id, true));
                    }
                    return creation_fields(ui, name, !creating, actions.rust, labels)
                        .map(|(name, create)| create_edit(name, create, actions.rust));
                }
            }
            if ui
                .button("Open Script")
                .on_hover_text("Open in your external code editor.")
                .clicked()
            {
                ui.close();
                return Some(InspectorEdit::OpenScript(source.clone()));
            }
            None
        })
        .and_then(|response| response.inner)
}

pub(super) fn edit_button(
    ui: &mut egui::Ui,
    enabled: bool,
    source: &AssetId,
) -> Option<InspectorEdit> {
    icon_button(ui, enabled, Icon::Edit, "Edit Script")
        .clicked()
        .then(|| InspectorEdit::EditScript(source.clone()))
}

#[derive(Clone, Copy)]
enum Icon {
    More,
    Edit,
}

fn icon_button(ui: &mut egui::Ui, enabled: bool, icon: Icon, label: &str) -> egui::Response {
    let size = ui.spacing().interact_size.y;
    let response = ui
        .add_enabled(
            enabled,
            egui::Button::new("")
                .small()
                .min_size(egui::Vec2::splat(size)),
        )
        .on_hover_text(label);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), label)
    });
    let center = response.rect.center();
    let color = ui.style().interact(&response).fg_stroke.color;
    let point = |x, y| center + egui::vec2(x, y);
    match icon {
        Icon::More => {
            for x in [-4.0, 0.0, 4.0] {
                ui.painter().circle_filled(point(x, 0.0), 1.15, color);
            }
        }
        Icon::Edit => {
            let outline = egui::Stroke::new(1.2, color);
            ui.painter().add(egui::Shape::closed_line(
                vec![
                    point(-5.0, 5.0),
                    point(-4.0, 1.5),
                    point(3.0, -5.5),
                    point(5.5, -3.0),
                    point(-1.5, 4.0),
                ],
                outline,
            ));
            ui.painter()
                .line_segment([point(1.0, -3.5), point(3.5, -1.0)], outline);
        }
    }
    response
}

pub(super) fn create_edit(name: String, create: bool, rust: bool) -> InspectorEdit {
    if rust {
        InspectorEdit::CreateRustScript { name, create }
    } else {
        InspectorEdit::CreateScript { name }
    }
}

pub(super) fn create(
    ui: &mut egui::Ui,
    name: &mut String,
    editable: bool,
    rust: bool,
    conflict: Option<&str>,
) -> Option<(String, bool)> {
    let labels = creation_labels(rust);
    let mut response = ui
        .add_enabled(editable, egui::Button::new(labels.label).small())
        .on_hover_text(labels.tooltip);
    if let Some(reason) = conflict {
        response = response.on_disabled_hover_text(reason);
    }
    let popup = egui::Popup::from_toggle_button_response(&response);
    if !editable || !ui.is_enabled() {
        egui::Popup::close_id(ui.ctx(), popup.get_id());
        return None;
    }
    let opening = response.clicked() && !popup.is_open();
    popup
        .width(242.0)
        .gap(4.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            if opening {
                name.clear();
            }
            creation_fields(ui, name, opening, rust, labels)
        })
        .and_then(|response| response.inner)
}

struct CreationLabels {
    label: &'static str,
    tooltip: &'static str,
    hint: &'static str,
    instructions: &'static str,
    create: &'static str,
}

fn creation_labels(rust: bool) -> CreationLabels {
    if rust {
        CreationLabels {
            label: "Rust Script…",
            tooltip: "Create or open a project Rust script in the Scripts dock.",
            hint: "entity_motion",
            instructions: "Use Build or Build & Play to attach the compiled script.",
            create: "Create Script",
        }
    } else {
        CreationLabels {
            label: "Create Script…",
            tooltip: "Create a Luau file in this project and attach it to the entity.",
            hint: "entity-motion",
            instructions: "Play to see the starter script move this entity.",
            create: "Create & Attach",
        }
    }
}

fn creation_fields(
    ui: &mut egui::Ui,
    name: &mut String,
    focus: bool,
    rust: bool,
    labels: CreationLabels,
) -> Option<(String, bool)> {
    let label = ui.label("Script name");
    let input = ui
        .add(
            egui::TextEdit::singleline(name)
                .id_salt("script-name")
                .hint_text(labels.hint)
                .desired_width(222.0)
                .char_limit(248),
        )
        .labelled_by(label.id);
    if focus {
        input.request_focus();
    }
    ui.weak(labels.instructions);
    let named = !name.trim().is_empty();
    let enter = input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    let create = ui
        .add_enabled(named, egui::Button::new(labels.create))
        .clicked();
    let open = rust
        && ui
            .add_enabled(named, egui::Button::new("Open Existing"))
            .on_hover_text("Open an existing project Rust crate by its name.")
            .clicked();
    (named && (create || enter || open)).then(|| {
        ui.close();
        (name.trim().to_owned(), !open)
    })
}
