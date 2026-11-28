use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{CollisionLayer, MAX_COLLISION_LAYERS};

const ID_PREFIX: &str = "collision/";

pub(super) struct LayerEditor {
    committed: Vec<CollisionLayer>,
    draft: Vec<CollisionLayer>,
    new_id: String,
    new_name: String,
}

impl Default for LayerEditor {
    fn default() -> Self {
        Self {
            committed: Vec::new(),
            draft: Vec::new(),
            new_id: ID_PREFIX.into(),
            new_name: String::new(),
        }
    }
}

impl LayerEditor {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        committed: &[CollisionLayer],
    ) -> Option<Vec<CollisionLayer>> {
        if self.committed.as_slice() != committed {
            self.committed = committed.to_vec();
            self.draft = committed.to_vec();
        }
        if self.draft.is_empty() {
            ui.weak("No collision layers defined.");
        }
        let mut remove = None;
        for layer in &mut self.draft {
            ui.push_id(layer.id.as_str(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.monospace(layer.id.as_str());
                    if ui.small_button("Remove").clicked() {
                        remove = Some(layer.id.clone());
                    }
                });
                let label = ui.label("Display name");
                ui.add(
                    egui::TextEdit::singleline(&mut layer.name)
                        .desired_width(ui.available_width())
                        .char_limit(CollisionLayer::MAX_NAME_LEN),
                )
                .labelled_by(label.id);
                ui.separator();
            });
        }
        if let Some(id) = remove {
            self.draft.retain(|layer| layer.id != id);
        }

        ui.add_enabled_ui(self.draft.len() < MAX_COLLISION_LAYERS, |ui| {
            self.add_layer(ui);
        });
        if self.draft.len() == MAX_COLLISION_LAYERS {
            ui.weak(format!(
                "Maximum of {MAX_COLLISION_LAYERS} collision layers."
            ));
        }
        ui.separator();

        let changed = self.draft != self.committed;
        let valid = self
            .draft
            .iter()
            .all(|layer| CollisionLayer::valid_name(&layer.name));
        if !valid {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "Enter a display name for each layer.",
            );
        }
        let mut apply = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(changed && valid, egui::Button::new("Apply layers"))
                .clicked()
            {
                apply = Some(self.draft.clone());
            }
            if ui
                .add_enabled(changed, egui::Button::new("Revert draft"))
                .clicked()
            {
                self.draft.clone_from(&self.committed);
            }
        });
        apply
    }

    fn add_layer(&mut self, ui: &mut egui::Ui) {
        let label = ui.label("New layer ID");
        ui.add(
            egui::TextEdit::singleline(&mut self.new_id)
                .desired_width(ui.available_width())
                .char_limit(255),
        )
        .labelled_by(label.id)
        .on_hover_text(
            "Colliders reference this ID. It stays fixed when the display name changes.",
        );
        let label = ui.label("New display name");
        ui.add(
            egui::TextEdit::singleline(&mut self.new_name)
                .desired_width(ui.available_width())
                .char_limit(CollisionLayer::MAX_NAME_LEN),
        )
        .labelled_by(label.id);

        let id = AssetId::parse(self.new_id.trim());
        let duplicate = id
            .as_ref()
            .is_ok_and(|id| self.draft.iter().any(|layer| &layer.id == id));
        let add = ui.add_enabled(
            !duplicate && id.is_ok() && CollisionLayer::valid_name(&self.new_name),
            egui::Button::new("Add layer"),
        );
        let add = if duplicate {
            add.on_disabled_hover_text("That layer ID already exists.")
        } else if id.is_err() {
            add.on_disabled_hover_text("Use lowercase letters, numbers, underscores, and hyphens in slash-separated ID components.")
        } else {
            add.on_disabled_hover_text("Enter a display name.")
        };
        if add.clicked()
            && let Ok(id) = id
        {
            self.draft.push(CollisionLayer {
                id,
                name: self.new_name.trim().to_owned(),
            });
            ID_PREFIX.clone_into(&mut self.new_id);
            self.new_name.clear();
        }
    }
}
