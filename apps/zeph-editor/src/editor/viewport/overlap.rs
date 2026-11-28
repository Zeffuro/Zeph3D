use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Popup, SetOpenCommand};

use super::{Editor, Preview, render_pixel, scene_entities};

pub(super) struct Selection {
    scene: String,
    revision: u64,
    entities: Vec<(String, String)>,
}

impl Editor {
    pub(super) fn interact_overlapping_selection(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
    ) -> bool {
        let popup = response.id.with("overlapping-entities");
        let was_open = Popup::is_id_open(ui.ctx(), popup);
        let allowed = !self.has_gesture()
            && !self.session.has_active_transaction()
            && !self.terrain_tools.enabled;
        let opening = allowed
            && response.secondary_clicked()
            && ui.input(|input| alt_secondary_release(&input.events));
        if opening {
            self.viewport_tools.overlap = self.overlapping_entities(response);
        }
        let selection = self.viewport_tools.overlap.as_ref().filter(|selection| {
            allowed
                && selection.scene == self.selected
                && selection.revision == self.session.revision()
        });
        let request = if opening {
            Some(SetOpenCommand::Bool(selection.is_some()))
        } else if response.clicked() || selection.is_none() {
            Some(SetOpenCommand::Bool(false))
        } else {
            None
        };
        if let Some(selection) = selection {
            let choice = Popup::context_menu(response)
                .id(popup)
                .open_memory(request)
                .show(|ui| {
                    ui.heading("Select under cursor");
                    if selection.entities.is_empty() {
                        ui.weak("No selectable entities here");
                    }
                    egui::ScrollArea::vertical()
                        .max_height(280.0)
                        .show(ui, |ui| {
                            for (id, name) in &selection.entities {
                                let selected = self.entities.selected() == Some(id.as_str());
                                if ui
                                    .selectable_label(selected, name)
                                    .on_hover_text(id)
                                    .clicked()
                                {
                                    ui.close();
                                    return Some(id.clone());
                                }
                            }
                            None
                        })
                        .inner
                })
                .and_then(|response| response.inner);
            if let Some(id) = choice {
                self.select_viewport_entity(Some(&id), false);
            }
        } else if was_open {
            Popup::close_id(ui.ctx(), popup);
        }
        opening || was_open
    }

    fn overlapping_entities(&self, response: &egui::Response) -> Option<Selection> {
        let cursor = render_pixel(response.rect, response.interact_pointer_pos()?)?;
        let frame = self
            .preview
            .as_ref()
            .and_then(Preview::authored_pick_frame)?;
        let scene = scene_entities(&self.session, &self.selected)?;
        let hits = frame.overlapping(cursor);
        let mut names = HashMap::with_capacity(hits.len());
        let candidates: HashSet<_> = hits.iter().copied().collect();
        for entity in &scene.entities {
            let id = entity.id.as_str();
            if candidates.contains(id)
                && !scene.editor_state(id).locked
                && !self.entities.is_hidden(id)
            {
                names.insert(id, &entity.name);
            }
        }
        let entities = hits
            .into_iter()
            .filter_map(|id| Some((id.to_owned(), names.get(id)?.to_string())))
            .collect();
        Some(Selection {
            scene: self.selected.clone(),
            revision: self.session.revision(),
            entities,
        })
    }
}

fn alt_secondary_release(events: &[egui::Event]) -> bool {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            egui::Event::PointerButton {
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers,
                ..
            } => Some(modifiers.alt),
            _ => None,
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlap_click_uses_its_modifiers_when_alt_is_released_in_the_same_frame() {
        let click = |alt, pressed| egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers {
                alt,
                ..egui::Modifiers::NONE
            },
        };
        assert!(alt_secondary_release(&[
            click(true, false),
            egui::Event::PointerMoved(egui::pos2(1.0, 0.0)),
        ]));
        assert!(!alt_secondary_release(&[
            click(true, true),
            click(false, false)
        ]));
        assert!(!alt_secondary_release(&[click(true, true)]));
    }
}
