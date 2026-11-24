use eframe::egui;
use zeph_render::editing::EditCommand;
use zeph_render::{DuelBox, DuelSettings};

use super::{Editor, scene_entities};

pub(super) const SET_DUEL: &str = "set_duel";

#[derive(Default)]
pub(super) struct Draft(Option<Fields>);

struct Fields {
    scene: String,
    revision: u64,
    value: DuelSettings,
}

impl Editor {
    pub(super) fn editable_duel_settings(&self) -> Option<DuelSettings> {
        let scene = scene_entities(&self.session, &self.selected)?;
        if let Some(duel) = &scene.duel {
            return Some((**duel).clone());
        }
        if scene.character.is_some() || scene.navigation.is_some() {
            return None;
        }
        let selected = self.entities.selected();
        let mut roots: Vec<_> = scene
            .entities
            .iter()
            .filter(|entity| entity.parent.is_none())
            .collect();
        roots.sort_by_key(|entity| Some(entity.id.as_str()) != selected);
        Some(DuelSettings {
            fighters: [roots.first()?.id.clone(), roots.get(1)?.id.clone()],
            units_per_world: 1000,
            show_boxes: true,
            rules: DuelSettings::default_rules(),
        })
    }

    pub(super) fn duel_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let Some(current) = scene.duel.as_deref() else {
            return;
        };
        let revision = self.session.revision();
        let slot = &mut self.duel_draft.0;
        if slot
            .as_ref()
            .is_none_or(|fields| fields.scene != self.selected || fields.revision != revision)
        {
            *slot = Some(Fields {
                scene: self.selected.clone(),
                revision,
                value: current.clone(),
            });
        }
        let draft = &mut slot.as_mut().expect("duel draft").value;
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut apply = None;
        ui.collapsing("Duel frame data", |ui| {
            ui.add_enabled_ui(editable, |ui| {
                for (index, id) in draft.fighters.iter_mut().enumerate() {
                    let name = scene
                        .entities
                        .iter()
                        .find(|entity| entity.id == *id)
                        .map_or("Select root", |entity| entity.name.as_str());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(if index == 0 { "Player 1" } else { "Player 2" });
                        egui::ComboBox::from_id_salt(("duel fighter", index))
                            .selected_text(name)
                            .show_ui(ui, |ui| {
                                for entity in scene
                                    .entities
                                    .iter()
                                    .filter(|entity| entity.parent.is_none())
                                {
                                    ui.selectable_value(id, entity.id.clone(), &entity.name)
                                        .on_hover_text(&entity.id);
                                }
                            });
                    });
                }
                ui.checkbox(&mut draft.show_boxes, "Show collision boxes in Play");
                ui.collapsing("Stage and round", |ui| {
                    number(
                        ui,
                        "Combat units per world unit",
                        &mut draft.units_per_world,
                    );
                    number(ui, "Stage half width", &mut draft.rules.arena_half_width);
                    number(ui, "Spawn distance", &mut draft.rules.spawn_distance);
                    number(ui, "Movement per tick", &mut draft.rules.walk_speed);
                    number(ui, "Push half width", &mut draft.rules.push_half_width);
                    number(ui, "Health", &mut draft.rules.max_health);
                    number(ui, "Round ticks", &mut draft.rules.round_ticks);
                    number(
                        ui,
                        "Input buffer ticks",
                        &mut draft.rules.input_buffer_ticks,
                    );
                });
                ui.collapsing("Hurt box", |ui| edit_box(ui, &mut draft.rules.hurtbox));
                ui.collapsing("Strike", |ui| {
                    let strike = &mut draft.rules.strike;
                    number(ui, "Startup ticks", &mut strike.startup);
                    number(ui, "Active ticks", &mut strike.active);
                    number(ui, "Recovery ticks", &mut strike.recovery);
                    number(ui, "Hitstop ticks", &mut strike.hitstop);
                    number(ui, "Hitstun ticks", &mut strike.hitstun);
                    number(ui, "Damage", &mut strike.damage);
                    ui.collapsing("Hit box", |ui| edit_box(ui, &mut strike.hitbox));
                });
                ui.horizontal_wrapped(|ui| {
                    let changed = draft != current;
                    if ui
                        .add_enabled(changed, egui::Button::new("Apply duel settings"))
                        .clicked()
                    {
                        apply = Some(draft.clone());
                    }
                    if ui
                        .add_enabled(changed, egui::Button::new("Revert changes"))
                        .clicked()
                    {
                        draft.clone_from(current);
                    }
                });
            });
        });
        if let Some(value) = apply {
            self.execute(EditCommand::SetDuel {
                scene: self.selected.clone(),
                duel: Some(Box::new(value)),
            });
        }
    }
}

fn edit_box(ui: &mut egui::Ui, bounds: &mut DuelBox) {
    number(ui, "Center X", &mut bounds.x);
    number(ui, "Center Y", &mut bounds.y);
    number(ui, "Half width", &mut bounds.half_width);
    number(ui, "Half height", &mut bounds.half_height);
}

fn number(ui: &mut egui::Ui, label: &str, data: &mut impl egui::emath::Numeric) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(data));
    });
}
