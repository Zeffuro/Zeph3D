use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::{AnimationControllerSample, AnimationInputValue, AnimationMachineSnapshot};

use super::Editor;
use crate::editor::{
    entities::{EntityEditor, HierarchyAction, HierarchyOptions},
    ui_authoring,
    workbench_inspector::{inspector_identity, property_row},
};

#[cfg(test)]
mod tests;

impl Editor {
    pub(in crate::editor) fn prepare_play_hierarchy(&mut self) {
        let Some(play) = self.play.session.as_mut() else {
            return;
        };
        play.spawned_hierarchy.refresh(&play.renderer);
        if play.visiting_hierarchy.is_some() || self.play.authored_hierarchy.is_some() {
            return;
        }
        if let Some(scene) = self.session.project().scenes[play.scene].entities() {
            let view = self.entities.play_view(scene);
            self.play.authored_hierarchy =
                Some(Box::new(std::mem::replace(&mut self.entities, view)));
        }
    }

    pub(in crate::editor) fn authored_hierarchy(&self) -> &EntityEditor {
        self.play
            .authored_hierarchy
            .as_deref()
            .unwrap_or(&self.entities)
    }

    pub(in crate::editor) fn select_play_entity(
        &mut self,
        id: Option<&str>,
        additive: bool,
    ) -> Result<()> {
        self.prepare_play_hierarchy();
        let play = self
            .play
            .session
            .as_mut()
            .context("Start Play to inspect a running entity")?;
        let scene = &self.session.project().scenes[play.scene];
        let entities = scene
            .entities()
            .context("This scene has no authored entities")?;
        ensure!(
            id.is_none_or(|id| !entities.editor_state(id).locked),
            "Selection is locked for this entity"
        );
        let hierarchy = play
            .visiting_hierarchy
            .as_deref_mut()
            .unwrap_or(&mut self.entities);
        ensure!(
            hierarchy.select_entity(&scene.id, entities, id, additive),
            "Entity is unavailable in the playing scene"
        );
        play.spawned_hierarchy.clear_selection();
        Ok(())
    }

    pub(in crate::editor) fn play_hierarchy(&mut self, ui: &mut egui::Ui) {
        self.prepare_play_hierarchy();
        let Some(play) = self.play.session.as_mut() else {
            return;
        };
        let scene = &self.session.project().scenes[play.scene];
        ui.strong(&scene.title).on_hover_text(&scene.id);
        let Some(entities) = scene.entities() else {
            ui.weak("This scene has no authored entities.");
            return;
        };
        let widgets = ui_authoring::hierarchy_widgets(
            &self.session,
            &scene.id,
            self.assets.textures(),
            None,
            play.renderer.menu().map(|menu| menu.ui().layer()),
        );
        let hierarchy = play
            .visiting_hierarchy
            .as_deref_mut()
            .unwrap_or(&mut self.entities);
        let action = hierarchy.browser_with_widgets(
            ui,
            &scene.id,
            entities,
            None,
            widgets,
            HierarchyOptions {
                spawned: Some(&mut play.spawned_hierarchy),
                ..Default::default()
            },
        );
        if matches!(action, Some(HierarchyAction::SelectionChanged)) {
            Self::request_ui_inspector(ui.ctx());
        }
    }

    pub(in crate::editor) fn inspected_hierarchy(&self) -> &EntityEditor {
        self.play
            .session
            .as_ref()
            .and_then(|play| play.visiting_hierarchy.as_deref())
            .unwrap_or(&self.entities)
    }

    pub(in crate::editor) fn inspecting_spawned_entity(&self) -> bool {
        self.play
            .session
            .as_ref()
            .is_some_and(|play| play.spawned_hierarchy.selected().is_some())
    }

    pub(in crate::editor) fn play_inspector_header(&self, ui: &mut egui::Ui) {
        let Some(play) = self.play.session.as_ref() else {
            return;
        };
        if let Some(entity) = play.spawned_hierarchy.selected() {
            let instance = format!("Spawned prefab · Instance #{}", entity.instance);
            inspector_identity(ui, &entity.name, &instance, &entity.source, None, false);
            property_row(ui, "Prefab", |ui, label| {
                ui.add(egui::Label::new(&entity.source).truncate())
                    .on_hover_text(&entity.source)
                    .labelled_by(label);
            });
            let machine = play.renderer.inspect_spawned_animation_with_inputs(
                entity.entity,
                |snapshot, inputs| {
                    animation_rows(
                        ui,
                        snapshot,
                        inputs.into_iter().flat_map(|props| props.inputs()),
                    );
                },
            );
            if machine.is_none() {
                play.renderer
                    .inspect_spawned_direct_clip(entity.entity, |clip| {
                        property_row(ui, "Current clip", |ui, label| {
                            let name = clip
                                .name
                                .map_or_else(|| format!("Clip {}", clip.index + 1), str::to_owned);
                            ui.label(format!("{name} · {:.2} s", clip.seconds))
                                .labelled_by(label);
                        });
                        clip_progress(ui, clip.progress);
                    });
            }
            ui.separator();
            return;
        }
        let scene = &self.session.project().scenes[play.scene];
        let hierarchy = self.inspected_hierarchy();
        let entity = scene
            .entities()
            .and_then(|scene| hierarchy.selected_entity(scene));
        if let Some(entity) = entity {
            let count = hierarchy.selection_count();
            let summary = (count > 1).then(|| format!("{count} entities selected"));
            inspector_identity(
                ui,
                &entity.name,
                &entity.id,
                &entity.id,
                summary.as_deref(),
                false,
            );
            if count == 1 {
                if let Some(body) = play.renderer.rigid_body_3d_snapshot(&entity.id) {
                    for (title, [x, y, z]) in [
                        ("World position", body.position),
                        ("Linear velocity", body.velocity),
                    ] {
                        property_row(ui, title, |ui, label| {
                            ui.label(format!("{x:.2}, {y:.2}, {z:.2}"))
                                .labelled_by(label);
                        });
                    }
                }
                play.renderer.inspect_animation_machine_with_inputs(
                    &entity.id,
                    |snapshot, inputs| {
                        animation_rows(
                            ui,
                            snapshot,
                            inputs.into_iter().flat_map(|props| props.inputs()),
                        );
                    },
                );
                if let Some((state, ticks)) = play.renderer.behavior_machine_status(&entity.id) {
                    property_row(ui, "Gameplay state", |ui, label| {
                        ui.label(format!("{state} · {ticks} ticks"))
                            .labelled_by(label);
                    });
                }
            }
        } else {
            ui.heading(&scene.title);
        }
        ui.separator();
    }
}

fn animation_rows<'a>(
    ui: &mut egui::Ui,
    snapshot: AnimationMachineSnapshot<'_>,
    inputs: impl Iterator<Item = (&'a str, AnimationInputValue)>,
) {
    property_row(ui, "Current state", |ui, label| {
        ui.label(format!("{} · {:.2} s", snapshot.state, snapshot.seconds))
            .labelled_by(label);
    });
    clip_progress(ui, snapshot.clip_progress);
    if let Some(previous) = snapshot.previous {
        property_row(ui, "Active transition", |ui, label| {
            ui.label(format!(
                "{previous} to {} · {:.0}%",
                snapshot.state,
                snapshot.blend * 100.0
            ))
            .labelled_by(label);
        });
    }
    if let Some(controller) = snapshot.controller {
        animation_controller_rows(ui, controller);
    }
    let mut inputs = inputs.peekable();
    if inputs.peek().is_some() {
        ui.strong("Transition inputs");
    }
    for (name, value) in inputs {
        property_row(ui, name, |ui, label| {
            let value = match value {
                AnimationInputValue::Toggle(true) => "On".into(),
                AnimationInputValue::Toggle(false) => "Off".into(),
                AnimationInputValue::Number(value) => value.to_string(),
            };
            ui.label(value).labelled_by(label);
        });
    }
}

fn clip_progress(ui: &mut egui::Ui, progress: f32) {
    property_row(ui, "Clip progress", |ui, label| {
        ui.label(format!("{:.0}%", progress * 100.0))
            .labelled_by(label);
    });
}

fn animation_controller_rows(ui: &mut egui::Ui, controller: AnimationControllerSample) {
    let speed_row = |ui: &mut egui::Ui, title, speed: f32, units| {
        property_row(ui, title, |ui, label| {
            ui.label(format!("{speed:.2} {units}")).labelled_by(label);
        });
    };
    match controller {
        AnimationControllerSample::Spatial {
            grounded,
            auto_stepping,
            horizontal_speed,
            vertical_speed,
        } => {
            let contact = match (grounded, auto_stepping) {
                (true, false) => "Grounded",
                (false, false) => "Airborne",
                (true, true) => "Grounded · Autostep",
                (false, true) => "Airborne · Autostep",
            };
            property_row(ui, "Ground contact", |ui, label| {
                ui.label(contact).labelled_by(label);
            });
            speed_row(ui, "Horizontal speed", horizontal_speed, "m/s");
            speed_row(ui, "Vertical speed", vertical_speed, "m/s");
        }
        AnimationControllerSample::Planar { speed } => {
            speed_row(ui, "Movement speed", speed, "units/s");
        }
    }
}
