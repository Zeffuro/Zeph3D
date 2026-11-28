use eframe::egui;
use zeph_render::{LocalLight, editing::EditCommand};

use super::{Editor, draft_actions, edit_light, light_label};
use crate::editor::{Document, workbench_inspector::property_section};

type LightDraft = (u64, Vec<LocalLight>);

impl Editor {
    pub(in crate::editor) fn attached_light_inspector(&mut self, ui: &mut egui::Ui) {
        if self.entities.selection_count() != 1 {
            return;
        }
        let Some(entity) = self.entities.selected() else {
            return;
        };
        let Some(current) = self.local_lights() else {
            return;
        };
        let attached = |light: &LocalLight| light.attached_to.as_deref() == Some(entity);
        let count = current.iter().filter(|light| attached(light)).count();
        if count == 0 {
            return;
        }
        let searching = self.entities.searching_properties();
        let visible = |light: &LocalLight| {
            attached(light)
                && self.entities.matches_property(&[
                    "light point spot type enabled color intensity range shadow tile cone angle",
                    "local position direction",
                    &light.name,
                ])
        };
        if !current.iter().any(visible) {
            return;
        }

        let project = self.document.as_ref().map(Document::path);
        let id = ui.make_persistent_id(("attached-lights", project, &self.selected, entity));
        let revision = self.session.revision();
        let mut draft = ui
            .data(|data| data.get_temp::<LightDraft>(id))
            .filter(|(at_revision, _)| *at_revision == revision)
            .map_or_else(|| current.to_vec(), |(_, lights)| lights);
        let editable = self.scene_navigation_enabled() && !self.has_gesture();
        let title = if count == 1 { "Light" } else { "Lights" };
        let apply = property_section(ui, title, true, searching, |ui| {
            if ui
                .small_button("Open Scene Settings")
                .on_hover_text("Manage attachments, world lights and directional shadows under Lighting and shadows")
                .clicked()
            {
                ui.data_mut(|data| data.insert_temp(scene_lighting_request_id(), true));
            }
            ui.add_enabled_ui(editable, |ui| {
                for (index, (light, authored)) in draft.iter_mut().zip(current).enumerate() {
                    if !visible(authored) {
                        continue;
                    }
                    ui.push_id(("attached-light", index), |ui| {
                        if count == 1 {
                            edit_light(ui, light, None);
                        } else {
                            property_section(ui, light_label(authored), false, searching, |ui| {
                                edit_light(ui, light, None);
                            });
                        }
                    });
                }
                draft_actions(ui, current, &mut draft)
            })
            .inner
        })
        .unwrap_or(false);

        if draft.as_slice() != current {
            ui.data_mut(|data| data.insert_temp(id, (revision, draft.clone())));
        } else {
            ui.data_mut(|data| data.remove::<LightDraft>(id));
        }
        if apply {
            self.execute(EditCommand::SetLocalLights {
                scene: self.selected.clone(),
                lights: draft,
            });
        }
    }

    pub(in crate::editor) fn take_scene_lighting_request(ctx: &egui::Context) -> bool {
        ctx.data_mut(|data| {
            let id = scene_lighting_request_id();
            let requested = data.get_temp::<bool>(id).unwrap_or(false);
            data.remove::<bool>(id);
            requested
        })
    }
}

fn scene_lighting_request_id() -> egui::Id {
    egui::Id::new("attached-light-scene-settings")
}

#[cfg(test)]
mod tests;
