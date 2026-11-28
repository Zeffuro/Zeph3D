use std::time::{Duration, Instant};

use eframe::egui;
use zeph_render::{ParticleEmitterSettings, editing::EditCommand};
use zeph_schedule::FIXED_HZ;

use super::{Editor, scene_entities};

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
        let mut staged = current.unwrap_or_default();
        let visible = !self.entities.is_hidden(entity);
        let ui_preview = self.runtime_ui_preview().is_some();
        let mut start_preview = false;
        let mut stop_preview = false;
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
            ui.push_id((&self.selected, entity), |ui| {
                super::workbench_inspector::property_section(
                    ui,
                    "Particle emitter",
                    true,
                    self.entities.searching_properties(),
                    |ui| {
                        ui.add_enabled_ui(editable, |ui| {
                            let Some(current) = current else {
                                if ui.button("Attach particle emitter").clicked() {
                                    change = Some(Some(ParticleEmitterSettings::default()));
                                }
                                return;
                            };

                            let changed = *draft != current;
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_enabled(changed, egui::Button::new("Apply emitter"))
                                    .on_hover_text(
                                        "Apply changes to the emitter and its viewport preview",
                                    )
                                    .clicked()
                                {
                                    change = Some(Some(*draft));
                                }
                                if ui.button("Remove emitter").clicked() {
                                    change = Some(None);
                                }
                            });
                            if let Some(preview) = &mut self.particle_preview
                                && preview.matches(&self.selected, entity)
                            {
                                let (stop, redraw) = preview.controls(ui);
                                stop_preview = stop;
                                self.preview_pending |= redraw;
                            } else {
                                start_preview = ui
                                    .add_enabled(
                                        !changed && visible && current.enabled && !ui_preview,
                                        egui::Button::new("Preview particles"),
                                    )
                                    .on_hover_text(
                                        "Preview the applied settings in the editor viewport",
                                    )
                                    .on_disabled_hover_text(if changed {
                                        "Apply the emitter settings first"
                                    } else if ui_preview {
                                        "Close the Runtime UI authoring preview first"
                                    } else {
                                        "Enable the emitter and reveal the entity first"
                                    })
                                    .clicked();
                            }
                            edit_emitter(ui, draft);
                        });
                    },
                );
            });
        }

        if start_preview {
            self.particle_preview = Some(Preview::new(&self.selected, entity, Instant::now()));
            self.preview_pending = true;
        }
        if let Some(emitter) = change {
            self.execute(EditCommand::SetParticleEmitter {
                scene: self.selected.clone(),
                entity: entity.to_owned(),
                emitter,
            });
            self.reconcile_particle_preview();
        }
        if stop_preview {
            self.stop_particle_preview();
        }
    }

    fn stop_particle_preview(&mut self) {
        self.preview_pending |= self.particle_preview.take().is_some();
    }

    pub(super) fn reconcile_particle_preview(&mut self) {
        if let Some(preview) = &self.particle_preview
            && (self.play.active()
                || self.runtime_ui_preview().is_some()
                || self.entities.selected().is_none_or(|entity| {
                    !preview.matches(&self.selected, entity) || self.entities.is_hidden(entity)
                })
                || self
                    .selected_particle_emitter()
                    .is_none_or(|settings| !settings.enabled))
        {
            self.stop_particle_preview();
        }
    }

    pub(super) fn schedule_particle_preview(
        &mut self,
        ctx: &egui::Context,
        editing_viewport: bool,
    ) -> bool {
        self.reconcile_particle_preview();
        if !editing_viewport && let Some(preview) = &self.particle_preview {
            let now = Instant::now();
            if let Some(delay) = preview.delay(now) {
                ctx.request_repaint_after(delay);
            }
            return preview.due(now);
        }
        false
    }
}

const PREVIEW_HZ: u128 = 30;
const NANOS_PER_SECOND: u128 = 1_000_000_000;

pub(super) struct Preview {
    scene: String,
    entity: String,
    started: Option<Instant>,
    base_tick: u64,
    last_sample: Option<u64>,
}

impl Preview {
    fn new(scene: &str, entity: &str, now: Instant) -> Self {
        Self {
            scene: scene.to_owned(),
            entity: entity.to_owned(),
            started: Some(now),
            base_tick: 0,
            last_sample: None,
        }
    }

    fn matches(&self, scene: &str, entity: &str) -> bool {
        self.scene == scene && self.entity == entity
    }

    fn tick(&self, now: Instant) -> u64 {
        let frames = self.started.map_or(0, |start| {
            now.saturating_duration_since(start).as_nanos() * PREVIEW_HZ / NANOS_PER_SECOND
        });
        let ticks = frames * u128::from(FIXED_HZ) / PREVIEW_HZ;
        self.base_tick
            .saturating_add(u64::try_from(ticks).unwrap_or(u64::MAX))
    }

    fn delay(&self, now: Instant) -> Option<Duration> {
        let phase = (now.saturating_duration_since(self.started?).as_nanos() * PREVIEW_HZ)
            % NANOS_PER_SECOND;
        Some(Duration::from_nanos(
            (NANOS_PER_SECOND - phase).div_ceil(PREVIEW_HZ) as u64,
        ))
    }

    pub(super) fn sample(&self, now: Instant) -> (&str, u64) {
        (&self.entity, self.tick(now))
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        self.last_sample != Some(self.tick(now))
    }

    pub(super) fn record_sample(&mut self, now: Instant) {
        self.last_sample = Some(self.tick(now));
    }

    pub(super) fn inspect(&self) -> serde_json::Value {
        serde_json::json!({"entity": self.entity, "running": self.started.is_some(), "sampled_tick": self.last_sample})
    }

    fn toggle(&mut self, now: Instant) {
        self.base_tick = self.tick(now);
        self.started = self.started.is_none().then_some(now);
    }

    fn controls(&mut self, ui: &mut egui::Ui) -> (bool, bool) {
        let now = Instant::now();
        let mut stop = false;
        let mut redraw = false;
        ui.horizontal_wrapped(|ui| {
            let running = self.started.is_some();
            if ui
                .button(if running {
                    "Pause preview"
                } else {
                    "Resume preview"
                })
                .clicked()
            {
                self.toggle(now);
                redraw = true;
            }
            if ui.button("Restart").clicked() {
                self.started = Some(now);
                self.base_tick = 0;
                redraw = true;
            }
            stop = ui.button("Stop").clicked();
        });
        let mut seconds = self.tick(now) as f64 / f64::from(FIXED_HZ);
        ui.add_enabled_ui(self.started.is_none(), |ui| {
            if field(
                ui,
                "Preview time",
                egui::DragValue::new(&mut seconds)
                    .range(0.0..=f64::from(u32::MAX))
                    .speed(0.05)
                    .fixed_decimals(2)
                    .suffix(" s"),
            )
            .on_hover_text("Pause the preview to scrub its time")
            .changed()
            {
                self.base_tick = (seconds * f64::from(FIXED_HZ)).round() as u64;
                redraw = true;
            }
        });
        (stop, redraw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particle_preview_clock_is_bounded_and_can_resume_after_scrubbing() {
        let start = Instant::now();
        let mut preview = Preview::new("course", "checkpoint", start);
        assert!(preview.due(start));
        preview.record_sample(start);
        assert!(!preview.due(start + Duration::from_millis(32)));
        let frame = start + Duration::from_millis(34);
        assert_eq!(preview.sample(frame), ("checkpoint", 2));
        assert!(preview.due(frame));

        preview.toggle(frame);
        let later = start + Duration::from_secs(8);
        assert_eq!(preview.sample(later), ("checkpoint", 2));
        assert_eq!(preview.delay(later), None);
        preview.base_tick = 41;
        preview.record_sample(later);
        assert!(!preview.due(later));
        preview.toggle(later);
        assert_eq!(
            preview.sample(later + Duration::from_millis(100)),
            ("checkpoint", 47)
        );
        assert!(preview.delay(later).unwrap() > Duration::ZERO);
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
        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(values) {
            super::theme::axis_drag(
                ui,
                axis,
                egui::DragValue::new(value).range(-32.0..=32.0).speed(0.05),
            );
        }
    });
}

pub(super) fn rgba(ui: &mut egui::Ui, label: &str, values: &mut [f32; 4]) {
    ui.label(label);
    ui.horizontal_wrapped(|ui| {
        let colors = super::theme::rgb_channels(ui)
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
