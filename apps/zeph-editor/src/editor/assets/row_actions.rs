use eframe::egui;

use super::{AssetBrowser, DraggedAsset, view::path_label};

pub(super) struct SceneCreation {
    pub editable: bool,
    pub requested: Option<usize>,
}

impl SceneCreation {
    pub fn button(&mut self, ui: &mut egui::Ui, row: usize) -> bool {
        if ui
            .add_enabled(self.editable, egui::Button::new("Create skinned scene"))
            .on_disabled_hover_text("Stop Play or finish the active edit")
            .clicked()
        {
            self.requested = Some(row);
            return true;
        }
        false
    }
}

impl AssetBrowser {
    pub(super) fn asset_sense(&self, number: usize) -> egui::Sense {
        let file = &self.index.files[number];
        if !file.source
            && file.id.is_some()
            && file.error.is_none()
            && self.index.identity_error(number).is_none()
        {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::click()
        }
    }

    pub(super) fn asset_response(
        &self,
        response: egui::Response,
        number: usize,
        create: &mut SceneCreation,
    ) -> egui::Response {
        let file = &self.index.files[number];
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(id) = file.id.as_ref().filter(|_| self.index.movable(number))
        {
            response.dnd_set_drag_payload(DraggedAsset {
                id: id.clone(),
                kind: file.kind,
                project_root: self.root.clone(),
            });
        }
        if self.animation_at(number).is_some() {
            response.context_menu(|ui| {
                if create.button(ui, number) {
                    ui.close();
                }
            });
        }
        response.on_hover_ui(|ui| {
            ui.set_max_width(ui.spacing().tooltip_width);
            ui.label(path_label(&file.path));
            if let Some(id) = &file.id {
                ui.monospace(id.as_str());
            }
        })
    }
}
