use eframe::egui::{self, RichText};
use zeph_render::editing::{CameraProjection, EditCommand};

use super::{
    ACCENT, Editor, MUTED,
    entities::{AnimationAssets, InspectorAssets},
    scene_entities,
};

impl Editor {
    pub(super) fn inspector_header(&mut self, ui: &mut egui::Ui) {
        let mode = self.inspector_mode();
        if let Some(scene) = scene_entities(&self.session, &self.selected) {
            let (selected, add) = self.entities.inspector_header(
                ui,
                &self.selected,
                scene,
                mode,
                !self.play.active(),
            );
            if let Some(add) = add {
                self.execute(add);
            }
            if selected {
                ui.separator();
                return;
            }
        }
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let title = &project.scenes[index].title;
        ui.add(egui::Label::new(RichText::new(title).heading()).truncate())
            .on_hover_text(title);
        ui.weak("Scene properties");
        ui.separator();
    }

    pub(super) fn inspector(&mut self, ui: &mut egui::Ui) {
        if let Some(scene) = scene_entities(&self.session, &self.selected) {
            let mode = self.inspector_mode();
            let edit = self.entities.inspector(
                ui,
                &self.selected,
                scene,
                InspectorAssets {
                    meshes: self.assets.meshes(),
                    materials: self.session.project().materials(),
                    extensions: Some(self.extensions.registry()),
                    animation: Some(AnimationAssets {
                        catalog: self.assets.animations(),
                        project: self.session.project(),
                        revision: self.session.revision(),
                    }),
                },
                mode,
            );
            self.update_inspector(edit);
            if self.entities.selected().is_some() {
                if self.selected_particle_emitter().is_some() {
                    self.particle_settings(ui);
                } else if self.entities.selection_count() != 1
                    || (!self.play.active() && !self.session.has_active_transaction())
                {
                    self.particle_draft = Default::default();
                }
                self.extension_inspector(ui);
                self.runtime_components_inspector(ui);
                return;
            }
        } else {
            self.cancel_inspector_gesture();
        }
        self.scene_properties(ui);
    }

    pub(super) fn scene_settings_panel(&mut self, ui: &mut egui::Ui) {
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let title = &project.scenes[index].title;
        ui.add(egui::Label::new(RichText::new(title).heading()).truncate())
            .on_hover_text(title);
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_enabled_ui(
                !self.play.active() && !self.session.has_active_transaction(),
                |ui| self.scene_properties(ui),
            );
        });
    }

    fn scene_properties(&mut self, ui: &mut egui::Ui) {
        let Ok(scene) = self.session.inspect_scene(&self.selected) else {
            return;
        };
        let title_changed = self.title != scene.scene.title;
        let background = scene.background();
        let projection = scene.camera_projection();
        let assets: Vec<_> = scene
            .assets
            .iter()
            .map(|asset| asset.as_str().to_owned())
            .collect();
        let project = self.session.project();
        let is_default = project
            .scene_index(None)
            .is_ok_and(|index| project.scenes[index].id == self.selected);
        ui.label(RichText::new(&self.selected).monospace().color(ACCENT));
        if let Some(mut cooked_materials) = self.visibility_materials()
            && ui
                .add_enabled(
                    !self.play.active()
                        && !self.session.has_active_transaction()
                        && self.hdr().is_none(),
                    egui::Checkbox::new(&mut cooked_materials, "Use cooked materials"),
                )
                .on_disabled_hover_text("Disable HDR lighting to change material mode.")
                .changed()
        {
            self.execute(EditCommand::SetVisibilityMaterials {
                scene: self.selected.clone(),
                cooked_materials,
            });
        }
        self.scene_transparency_settings(ui);
        self.scene_sprites(ui);
        self.scene_alpha_to_coverage(ui);
        self.scene_material_sampling(ui);
        self.animation_settings(ui);
        self.animation_marker_settings(ui);
        self.physics_collider_settings(ui);
        self.physics_hinge_settings(ui);
        self.physics_constraint_settings(ui);
        self.scene_hdr_settings(ui);
        self.local_light_settings(ui);
        self.shadow_cascade_settings(ui);
        self.fog_settings(ui);
        self.height_fog_settings(ui);
        self.bloom_settings(ui);
        self.grade_settings(ui);
        self.ao_settings(ui);
        self.terrain_settings(ui);
        self.character_settings(ui);
        self.board_settings(ui);
        self.duel_settings(ui);
        ui.add_space(10.0);
        ui.label("Scene title");
        ui.text_edit_singleline(&mut self.title);
        if ui
            .add_enabled(title_changed, egui::Button::new("Apply title"))
            .clicked()
        {
            self.execute(EditCommand::SetSceneTitle {
                scene: self.selected.clone(),
                title: self.title.clone(),
            });
        }
        ui.add_space(12.0);
        ui.label("Background · linear RGB");
        for ((channel, label), tint) in self
            .background
            .iter_mut()
            .zip(["Red", "Green", "Blue"])
            .zip(super::theme::RGB_CHANNELS)
        {
            ui.add(egui::Slider::new(channel, 0.0..=1.0).text(RichText::new(label).color(tint)));
        }
        if ui
            .add_enabled(
                self.background != background,
                egui::Button::new("Apply color"),
            )
            .clicked()
        {
            self.execute(EditCommand::SetSceneBackground {
                scene: self.selected.clone(),
                color: self.background,
            });
        }
        if let Some(projection) = projection {
            ui.add_space(12.0);
            ui.label("Scene camera projection")
                .on_hover_text("Projection used when the scene starts. The editor viewport has its own camera controls.");
            let mut selected = projection;
            egui::ComboBox::from_id_salt("projection")
                .selected_text(projection_name(selected))
                .show_ui(ui, |ui| {
                    for option in [CameraProjection::Perspective, CameraProjection::Isometric] {
                        ui.selectable_value(&mut selected, option, projection_name(option));
                    }
                });
            if selected != projection {
                self.execute(EditCommand::SetSceneProjection {
                    scene: self.selected.clone(),
                    projection: selected,
                });
            }
        }
        ui.add_space(12.0);
        let default_label = if is_default {
            "Default scene"
        } else {
            "Set as default scene"
        };
        if ui
            .add_enabled(!is_default, egui::Button::new(default_label))
            .clicked()
        {
            self.execute(EditCommand::SetDefaultScene {
                scene: self.selected.clone(),
            });
        }
        if !assets.is_empty() {
            ui.add_space(14.0);
            ui.separator();
            ui.label("Scene assets");
            for asset in assets {
                ui.add(egui::Label::new(RichText::new(&asset).monospace().color(MUTED)).truncate())
                    .on_hover_text(asset);
            }
        }
    }
}

fn projection_name(projection: CameraProjection) -> &'static str {
    match projection {
        CameraProjection::Perspective => "Perspective",
        CameraProjection::Isometric => "Isometric",
    }
}
