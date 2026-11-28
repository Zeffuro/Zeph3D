use eframe::egui;
use zeph_render::{SpriteAlphaMode, WorldSprite, editing::EditCommand};

use super::Editor;

pub(super) const SET_HYBRID_SPRITE: &str = "set_hybrid_sprite";

impl Editor {
    pub(super) fn world_sprites(&self) -> Option<&[WorldSprite]> {
        self.session
            .inspect_scene(&self.selected)
            .ok()?
            .scene
            .hybrid_sprites()
    }

    pub(super) fn scene_sprites(&mut self, ui: &mut egui::Ui) {
        let Ok(scene) = self.session.inspect_scene(&self.selected) else {
            return;
        };
        let Some(sprites) = scene.scene.hybrid_sprites() else {
            return;
        };
        let opaque = scene.scene.supports_opaque_sprites();
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let revision = self.session.revision();
        let document = self.document.as_ref().map(|document| document.path());
        let changed = ui.push_id((document, &self.selected, "world-sprites"), |ui| {
            let mut changed = None;
            ui.collapsing("World sprites", |ui| {
                for (index, &current) in sprites.iter().enumerate() {
                    ui.collapsing(format!("Sprite {}", index + 1), |ui| {
                        let id = ui.make_persistent_id("sprite-draft");
                        let (mut draft, _) = ui.data_mut(|data| {
                            data.get_temp::<(WorldSprite, u64)>(id)
                                .filter(|(_, stamp)| *stamp == revision)
                                .unwrap_or((current, revision))
                        });
                        ui.add_enabled_ui(editable, |ui| {
                            if sprite_fields(ui, &mut draft, opaque, current) {
                                changed = Some((index, draft));
                            }
                        });
                        ui.data_mut(|data| data.insert_temp(id, (draft, revision)));
                    });
                }
            });
            changed
        });
        if let Some((index, sprite)) = changed.inner {
            self.execute(EditCommand::SetHybridSprite {
                scene: self.selected.clone(),
                index,
                sprite,
            });
        }
    }
}

fn sprite_fields(
    ui: &mut egui::Ui,
    draft: &mut WorldSprite,
    opaque: bool,
    current: WorldSprite,
) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label("Position");
        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(&mut draft.position) {
            super::theme::axis_drag(
                ui,
                axis,
                egui::DragValue::new(value)
                    .range(-100.0..=100.0)
                    .speed(0.01),
            );
        }
    });
    ui.horizontal(|ui| {
        ui.label("Size");
        for (axis, value) in ["W ", "H "].into_iter().zip(&mut draft.size) {
            ui.add(
                egui::DragValue::new(value)
                    .prefix(axis)
                    .range(0.001..=100.0)
                    .speed(0.01),
            );
        }
    });
    ui.horizontal(|ui| {
        ui.label("Tint");
        let rgb: &mut [f32; 3] = (&mut draft.tint[..3])
            .try_into()
            .expect("RGB has three channels");
        ui.color_edit_button_rgb(rgb);
    });
    ui.horizontal(|ui| {
        ui.label("Alpha mode");
        ui.add_enabled_ui(opaque, |ui| {
            ui.selectable_value(&mut draft.alpha_mode, SpriteAlphaMode::Opaque, "Opaque");
            ui.selectable_value(&mut draft.alpha_mode, SpriteAlphaMode::Blend, "Blend");
        });
    });
    if draft.alpha_mode == SpriteAlphaMode::Blend {
        ui.add(egui::Slider::new(&mut draft.tint[3], 0.0..=1.0).text("Opacity"));
    } else {
        draft.tint[3] = 1.0;
    }
    ui.add_enabled(*draft != current, egui::Button::new("Apply sprite"))
        .clicked()
}
