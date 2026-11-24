use eframe::egui;
use zeph_render::components::{ComponentDescriptor, descriptors};
use zeph_render::editing::EditCommand;

use super::{ComponentInspector, SelectionView, matches_name, presence_edit};
use crate::editor::particles::SET_PARTICLE_EMITTER;

#[derive(Clone, Copy)]
enum Entry {
    Registered(&'static ComponentDescriptor),
    ParticleEmitter,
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
        let response = ui.add_enabled(editable, egui::Button::new("Add Component"));
        let popup = egui::Popup::from_toggle_button_response(&response);
        if !editable || ui.input(|input| !input.focused || input.key_pressed(egui::Key::Escape)) {
            egui::Popup::close_id(ui.ctx(), popup.get_id());
            return None;
        }
        let opening = response.clicked() && !popup.is_open();
        popup
            .width(242.0)
            .gap(4.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let selection = selection()?;
                self.choose_component(ui, &selection, opening)
                    .map(|entry| entry.add(&selection))
            })
            .and_then(|response| response.inner)
    }

    fn choose_component(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        opening: bool,
    ) -> Option<Entry> {
        if opening {
            self.add_query.clear();
        }
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.add_query)
                .hint_text("Search components")
                .desired_width(222.0)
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
        if entries.is_empty() {
            ui.weak(if query.is_empty() {
                "No components available"
            } else {
                "No matching components"
            });
            return None;
        }

        entries.sort_by_key(|entry| entry.label());
        let mut entry = (search.lost_focus()
            && ui.input(|input| input.key_pressed(egui::Key::Enter)))
        .then_some(entries[0]);
        let mut scroll = egui::ScrollArea::vertical().max_height(172.0);
        if opening || search.changed() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let row_height = ui.spacing().interact_size.y;
        scroll.show_rows(ui, row_height, entries.len(), |ui, rows| {
            for &candidate in &entries[rows] {
                if ui
                    .add_sized(
                        [ui.available_width(), row_height],
                        egui::Button::selectable(false, candidate.label()).truncate(),
                    )
                    .on_hover_text(candidate.id())
                    .clicked()
                {
                    entry = Some(candidate);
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
    matches_name(query, entry.label()) || matches_name(query, entry.id())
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
