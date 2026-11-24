use eframe::egui;
use zeph_render::{MATERIAL_ANISOTROPY_LEVELS, editing::EditCommand};

use super::Editor;

pub(super) const SET_MATERIAL_ANISOTROPY: &str = "set_material_anisotropy";

impl Editor {
    pub(super) fn material_anisotropy(&self) -> Option<u16> {
        let scene = self.session.inspect_scene(&self.selected).ok()?.scene;
        scene
            .supports_material_anisotropy()
            .then(|| scene.material_anisotropy())
    }

    pub(super) fn max_sampler_anisotropy(&self) -> Option<u16> {
        self.preview
            .as_ref()
            .map(|preview| preview.max_sampler_anisotropy())
    }

    pub(super) fn scene_material_sampling(&mut self, ui: &mut egui::Ui) {
        let Some(current) = self.material_anisotropy() else {
            return;
        };
        let mut selected = current;
        let editable = !self.play.active() && !self.session.has_active_transaction();
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                let label = ui.label("Material anisotropy");
                egui::ComboBox::from_id_salt("material-anisotropy")
                    .selected_text(factor_label(current))
                    .show_ui(ui, |ui| {
                        for level in MATERIAL_ANISOTROPY_LEVELS {
                            ui.selectable_value(&mut selected, level, factor_label(level));
                        }
                    })
                    .response
                    .labelled_by(label.id)
                    .on_hover_text("Keep detail at shallow viewing angles. Applies to trilinear material maps.");
            });
        });
        if let Some(maximum) = self.max_sampler_anisotropy().filter(|&max| current > max) {
            ui.weak(format!("Adapter limit {}", factor_label(maximum)));
        }
        if selected != current {
            self.execute(EditCommand::SetMaterialAnisotropy {
                scene: self.selected.clone(),
                anisotropy: selected,
            });
        }
    }
}

fn factor_label(value: u16) -> String {
    if value == 1 {
        "Off".into()
    } else {
        format!("{value}×")
    }
}
