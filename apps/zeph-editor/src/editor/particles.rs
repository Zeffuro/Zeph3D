use eframe::egui;
use zeph_render::{ParticleEmitterSettings, editing::EditCommand};

use super::{Editor, actions::PLAY_START, scene_entities};

pub(super) const SET_PARTICLE_EMITTER: &str = "set_particle_emitter";

#[derive(Default)]
pub(super) struct Draft(Option<EmitterDraft>);

struct EmitterDraft {
    scene: String,
    entity: String,
    revision: u64,
    settings: ParticleEmitterSettings,
}

impl Draft {
    fn value(
        &mut self,
        scene: &str,
        entity: &str,
        revision: u64,
        current: ParticleEmitterSettings,
    ) -> &mut ParticleEmitterSettings {
        if self.0.as_ref().is_none_or(|draft| {
            draft.scene != scene || draft.entity != entity || draft.revision != revision
        }) {
            self.0 = Some(EmitterDraft {
                scene: scene.to_owned(),
                entity: entity.to_owned(),
                revision,
                settings: current,
            });
        }
        &mut self.0.as_mut().expect("particle settings draft").settings
    }
}

impl Editor {
    pub(super) fn selected_particle_emitter(&self) -> Option<ParticleEmitterSettings> {
        if self.entities.selection_count() != 1 {
            return None;
        }
        scene_entities(&self.session, &self.selected)?
            .particle_emitter(self.entities.selected()?)
            .copied()
    }

    pub(super) fn particle_settings(&mut self, ui: &mut egui::Ui) {
        let Some(entity) = self
            .entities
            .selected()
            .filter(|_| self.entities.selection_count() == 1)
        else {
            self.particle_draft.0 = None;
            return;
        };
        let current = self.selected_particle_emitter();
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut change = None;
        let mut preview = false;
        let mut staged = current.unwrap_or_default();
        let draft = match current {
            Some(settings) if editable => {
                self.particle_draft
                    .value(&self.selected, entity, self.session.revision(), settings)
            }
            None if editable => {
                self.particle_draft.0 = None;
                &mut staged
            }
            _ => &mut staged,
        };

        if self.entities.shows_particle_emitter() {
            egui::CollapsingHeader::new("Particle emitter")
                .id_salt((&self.selected, entity))
                .default_open(true)
                .show(ui, |ui| {
                    ui.add_enabled_ui(editable, |ui| {
                        let Some(current) = current else {
                            if ui.button("Attach particle emitter").clicked() {
                                change = Some(Some(ParticleEmitterSettings::default()));
                            }
                            return;
                        };

                        ui.horizontal_wrapped(|ui| {
                            let changed = *draft != current;
                            if ui
                                .add_enabled(changed, egui::Button::new("Apply emitter"))
                                .clicked()
                            {
                                change = Some(Some(*draft));
                            }
                            preview = ui
                                .add_enabled(!changed, egui::Button::new("Preview in Play"))
                                .on_disabled_hover_text("Apply the emitter settings first")
                                .clicked();
                            if ui.button("Remove emitter").clicked() {
                                change = Some(None);
                            }
                        });
                        edit_emitter(ui, draft);
                    });
                });
        }

        if let Some(emitter) = change {
            self.execute(EditCommand::SetParticleEmitter {
                scene: self.selected.clone(),
                entity: entity.to_owned(),
                emitter,
            });
        }
        if preview && let Err(error) = self.invoke_action(PLAY_START, None) {
            self.error = Some(format!("{error:#}"));
        }
    }
}

fn edit_emitter(ui: &mut egui::Ui, draft: &mut ParticleEmitterSettings) {
    ui.checkbox(&mut draft.enabled, "Enabled");
    field(ui, "Seed", egui::DragValue::new(&mut draft.seed));
    field(
        ui,
        "Birth rate",
        egui::DragValue::new(&mut draft.rate)
            .range(1..=240)
            .suffix(" /s"),
    );
    field(
        ui,
        "Lifetime",
        egui::DragValue::new(&mut draft.lifetime_ticks)
            .range(1..=600)
            .suffix(" ticks"),
    )
    .on_hover_text("60 ticks per second");
    field(
        ui,
        "Live limit",
        egui::DragValue::new(&mut draft.max_particles).range(1..=128),
    );
    motion(ui, "Local velocity", &mut draft.velocity);
    field(
        ui,
        "Velocity jitter",
        egui::DragValue::new(&mut draft.velocity_jitter)
            .range(0.0..=32.0)
            .speed(0.05),
    );
    motion(ui, "Local acceleration", &mut draft.acceleration);
    for (label, size) in [
        ("Start size", &mut draft.start_size),
        ("End size", &mut draft.end_size),
    ] {
        field(
            ui,
            label,
            egui::DragValue::new(size).range(0.005..=5.0).speed(0.005),
        )
        .on_hover_text("World units");
    }
    ui.collapsing("Color (linear RGBA)", |ui| {
        rgba(ui, "Start", &mut draft.start_color);
        rgba(ui, "End", &mut draft.end_color);
    });
}

pub(super) fn field(ui: &mut egui::Ui, label: &str, value: egui::DragValue<'_>) -> egui::Response {
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(label);
        ui.add(value).labelled_by(label.id)
    })
    .inner
}

fn motion(ui: &mut egui::Ui, label: &str, values: &mut [f32; 3]) {
    ui.label(label);
    ui.horizontal_wrapped(|ui| {
        for (axis, value) in ["X ", "Y ", "Z "].into_iter().zip(values) {
            ui.add(
                egui::DragValue::new(value)
                    .prefix(axis)
                    .range(-32.0..=32.0)
                    .speed(0.05),
            );
        }
    });
}

pub(super) fn rgba(ui: &mut egui::Ui, label: &str, values: &mut [f32; 4]) {
    ui.label(label);
    ui.horizontal_wrapped(|ui| {
        let colors = super::theme::RGB_CHANNELS
            .into_iter()
            .chain([ui.visuals().text_color()]);
        for ((channel, value), color) in ["R", "G", "B", "A"].into_iter().zip(values).zip(colors) {
            ui.horizontal(|ui| {
                let label = ui.colored_label(color, channel);
                ui.add(egui::DragValue::new(value).range(0.0..=1.0).speed(0.01))
                    .labelled_by(label.id);
            });
        }
    });
}
