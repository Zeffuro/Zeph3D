use eframe::egui;
use zeph_render::{ScreenEdgeSettings, editing::EditCommand};

use super::{Editor, effect_label};

impl Editor {
    pub(in crate::editor) fn screen_edge_settings(&mut self, ui: &mut egui::Ui) {
        let current = self.screen_edges();
        let initial = current.unwrap_or(ScreenEdgeSettings {
            enabled: false,
            ..Default::default()
        });
        let draft = self
            .screen_edge_draft
            .value(&self.selected, self.session.revision(), || initial);
        let previous = *draft;
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut commit = false;
        egui::CollapsingHeader::new("Screen edges")
            .default_open(initial.enabled)
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    commit |= ui
                        .checkbox(&mut draft.enabled, "Enabled")
                        .on_hover_text("Outline visible opaque and cutout 3D surfaces. Uses an extra surface pass when ambient occlusion is off. Temporal AA uses the built-in appearance.")
                        .changed();
                    if !draft.enabled {
                        return;
                    }
                    ui.horizontal(|ui| {
                        effect_label(ui, "Color");
                        if let Some(color) = super::super::color::pick(ui, draft.color) {
                            draft.color = color;
                            commit = true;
                        }
                    });
                    for slider in [
                        egui::Slider::new(&mut draft.opacity, 0.0..=1.0).text("Opacity"),
                        egui::Slider::new(&mut draft.width, 1..=4).text("Width (px)"),
                        egui::Slider::new(&mut draft.depth_threshold, 0.001..=1.0)
                            .logarithmic(true)
                            .text("Depth threshold"),
                        egui::Slider::new(&mut draft.crease_angle, 0.0..=89.0)
                            .step_by(1.0)
                            .text("Crease angle (0 = off)"),
                    ] {
                        let response = ui.add(slider.update_while_editing(false));
                        commit |= response.drag_stopped()
                            || (response.changed() && !response.dragged());
                    }
                });
            });
        self.preview_pending |= *draft != previous;
        let value = *draft;
        if commit && value != initial {
            self.execute(EditCommand::SetScreenEdges {
                scene: self.selected.clone(),
                screen_edges: Some(value),
            });
        }
    }
}
