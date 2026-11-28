use eframe::egui;
use zeph_render::components::{
    CAMERA_OBSTACLE_ID, ComponentDescriptor, LUAU_SCRIPT_ID, WASM_SCRIPT_ID, descriptors,
};
use zeph_render::editing::EditCommand;

use super::{ComponentInspector, SelectionView, matches_name, presence_edit, script};
use crate::editor::particles::SET_PARTICLE_EMITTER;
use crate::editor::workbench_inspector::inspector_button_width;

const ADD_COMPONENT: &str = "Add Component";
const PICKER_WIDTH: f32 = 248.0;

pub(in super::super) fn add_button_width(ui: &egui::Ui) -> f32 {
    inspector_button_width(ui, ADD_COMPONENT)
}

#[derive(Clone, Copy)]
enum Entry {
    Registered(&'static ComponentDescriptor),
    ParticleEmitter,
}

#[derive(Clone, Copy)]
enum Row {
    Heading(&'static str),
    Component(Entry),
}

impl Entry {
    fn label(self) -> &'static str {
        match self {
            Self::Registered(descriptor) => descriptor.label,
            Self::ParticleEmitter => "Particle Emitter",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Registered(descriptor) => descriptor.id,
            Self::ParticleEmitter => SET_PARTICLE_EMITTER,
        }
    }

    fn category(self) -> &'static str {
        match self {
            Self::ParticleEmitter => "Effects",
            Self::Registered(descriptor) if descriptor.id == CAMERA_OBSTACLE_ID => "Camera",
            Self::Registered(descriptor)
                if matches!(descriptor.id, LUAU_SCRIPT_ID | WASM_SCRIPT_ID) =>
            {
                "Scripting"
            }
            Self::Registered(descriptor) if descriptor.id.starts_with("zeph/") => "Rendering",
            Self::Registered(_) => "Gameplay",
        }
    }

    fn add(self, selection: &SelectionView<'_>) -> EditCommand {
        match self {
            Self::Registered(descriptor) => presence_edit(selection, descriptor.id, true),
            Self::ParticleEmitter => EditCommand::SetParticleEmitter {
                scene: selection.scene.to_owned(),
                entity: selection.active.id.clone(),
                emitter: Some(Default::default()),
            },
        }
    }
}

impl ComponentInspector {
    pub(in super::super) fn picker<'a>(
        &mut self,
        ui: &mut egui::Ui,
        editable: bool,
        selection: impl FnOnce() -> Option<SelectionView<'a>>,
    ) -> Option<EditCommand> {
        let button_width = add_button_width(ui);
        let response = ui.add_enabled(
            editable,
            egui::Button::new(ADD_COMPONENT)
                .wrap_mode(egui::TextWrapMode::Extend)
                .min_size(egui::vec2(button_width, 0.0)),
        );
        let popup = egui::Popup::from_toggle_button_response(&response);
        if !editable || ui.input(|input| !input.focused || input.key_pressed(egui::Key::Escape)) {
            egui::Popup::close_id(ui.ctx(), popup.get_id());
            return None;
        }
        let opening = response.clicked() && !popup.is_open();
        let width = (ui.ctx().content_rect().width() - 16.0).clamp(0.0, PICKER_WIDTH);
        popup
            .width(width)
            .gap(4.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let selection = selection()?;
                self.choose_component(ui, &selection, opening, width)
                    .map(|entry| entry.add(&selection))
            })
            .and_then(|response| response.inner)
    }

    fn choose_component(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        opening: bool,
        width: f32,
    ) -> Option<Entry> {
        if opening {
            self.add_query.clear();
        }
        ui.set_width(width);
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.add_query)
                .hint_text("Search components")
                .desired_width(f32::INFINITY)
                .char_limit(128),
        );
        if opening {
            search.request_focus();
        }
        let query = self.add_query.trim().to_ascii_lowercase();
        let mut entries: Vec<_> = descriptors()
            .iter()
            .filter(|descriptor| can_attach(selection, descriptor))
            .map(Entry::Registered)
            .filter(|entry| matches_entry(&query, *entry))
            .collect();
        let emitter = Entry::ParticleEmitter;
        if selection.entities.len() == 1
            && selection
                .authored
                .particle_emitter(&selection.active.id)
                .is_none()
            && matches_entry(&query, emitter)
        {
            entries.push(emitter);
        }
        entries.sort_by_key(|entry| (entry.category(), entry.label()));
        let mut entry = None;
        if search.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
            entry = entries
                .iter()
                .copied()
                .find(|entry| script::add_conflict(selection, entry.id()).is_none());
        }
        let mut rows = Vec::new();
        let mut category = None;
        for candidate in entries {
            if category != Some(candidate.category()) {
                category = Some(candidate.category());
                rows.push(Row::Heading(candidate.category()));
            }
            rows.push(Row::Component(candidate));
        }
        let row_height = ui.spacing().interact_size.y;
        let height = (13.0 * row_height + 12.0 * ui.spacing().item_spacing.y)
            .min(0.6 * ui.ctx().content_rect().height());
        let mut scroll = egui::ScrollArea::vertical()
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false]);
        if opening || search.changed() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, row_height, rows.len().max(1), |ui, visible| {
            if rows.is_empty() {
                ui.weak(if query.is_empty() {
                    "No components available"
                } else {
                    "No matching components"
                });
                return;
            }
            for &row in &rows[visible] {
                let size = [ui.available_width(), row_height];
                match row {
                    Row::Heading(label) => {
                        ui.add_sized(size, egui::Label::new(egui::RichText::new(label).weak()));
                    }
                    Row::Component(candidate) => {
                        let conflict = script::add_conflict(selection, candidate.id());
                        let response = ui
                            .add_enabled_ui(conflict.is_none(), |ui| {
                                ui.add_sized(
                                    size,
                                    egui::Button::selectable(false, candidate.label()).truncate(),
                                )
                            })
                            .inner
                            .on_hover_text(candidate.id());
                        if let Some(reason) = conflict {
                            response.on_disabled_hover_text(reason);
                        } else if response.clicked() {
                            entry = Some(candidate);
                        }
                    }
                }
            }
        });
        if entry.is_some() {
            ui.close();
        }
        entry
    }
}

fn matches_entry(query: &str, entry: Entry) -> bool {
    query.split_whitespace().all(|word| {
        matches_name(word, entry.label())
            || matches_name(word, entry.id())
            || matches_name(word, entry.category())
    })
}

fn can_attach(selection: &SelectionView<'_>, descriptor: &ComponentDescriptor) -> bool {
    let mut missing = false;
    for entity in &selection.entities {
        match entity.components.get(descriptor.id) {
            Some(record) if record.descriptor().is_none() => return false,
            Some(_) => (),
            None => missing = true,
        }
    }
    missing
}
