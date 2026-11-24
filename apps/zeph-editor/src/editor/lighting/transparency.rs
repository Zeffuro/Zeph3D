use eframe::egui;
use zeph_render::{VisibilityTransparency, editing::EditCommand};

use super::{Editor, scene};

pub(in crate::editor) const SET_VISIBILITY_TRANSPARENCY: &str = "set_visibility_transparency";
pub(in crate::editor) const SET_ALPHA_TO_COVERAGE: &str = "set_scene_alpha_to_coverage";

pub(in crate::editor) fn transparency_label(mode: VisibilityTransparency) -> &'static str {
    match mode {
        VisibilityTransparency::Sorted => "Sorted",
        VisibilityTransparency::Weighted => "Weighted",
    }
}

impl Editor {
    pub(in crate::editor) fn alpha_to_coverage(&self) -> Option<bool> {
        let scene = scene(&self.session, &self.selected)?;
        scene
            .supports_alpha_to_coverage()
            .then(|| scene.alpha_to_coverage())
    }

    pub(in crate::editor) fn scene_alpha_to_coverage(&mut self, ui: &mut egui::Ui) {
        let Some(mut enabled) = self.alpha_to_coverage() else {
            return;
        };
        let editable = !self.play.active() && !self.session.has_active_transaction();
        if ui
            .add_enabled(
                editable,
                egui::Checkbox::new(&mut enabled, "Alpha-to-coverage"),
            )
            .on_hover_text(
                "Smooth masked edges with 4× MSAA. Applies to all masked meshes in this scene.",
            )
            .changed()
        {
            self.execute(EditCommand::SetSceneAlphaToCoverage {
                scene: self.selected.clone(),
                enabled,
            });
        }
    }

    pub(in crate::editor) fn visibility_transparency(&self) -> Option<VisibilityTransparency> {
        scene(&self.session, &self.selected)?.visibility_transparency()
    }

    pub(in crate::editor) fn scene_transparency_settings(&mut self, ui: &mut egui::Ui) {
        let Some(current) = self
            .visibility_transparency()
            .filter(|_| self.visibility_materials() == Some(true))
        else {
            return;
        };
        let mut mode = current;
        let editable = !self.play.active() && !self.session.has_active_transaction();
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                let label = ui.label("Indexed transparency");
                egui::ComboBox::from_id_salt("indexed-transparency")
                    .selected_text(transparency_label(current))
                    .show_ui(ui, |ui| {
                        for option in [
                            VisibilityTransparency::Sorted,
                            VisibilityTransparency::Weighted,
                        ] {
                            ui.selectable_value(&mut mode, option, transparency_label(option));
                        }
                    })
                    .response
                    .labelled_by(label.id)
                    .on_hover_text(
                        "Use Weighted for intersecting surfaces and Sorted for layered surfaces.",
                    );
            });
        });
        if mode != current {
            self.execute(EditCommand::SetVisibilityTransparency {
                scene: self.selected.clone(),
                transparency: mode,
            });
        }
    }
}
