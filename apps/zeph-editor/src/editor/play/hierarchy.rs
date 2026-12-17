use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::{
    AnimationControllerSample, AnimationInputValue, AnimationMachineSnapshot, DirectClipSnapshot,
    LocomotionSnapshot,
};

use super::{AuthoredObservation, Editor};
use crate::editor::{
    entities::{EntityEditor, HierarchyAction, HierarchyOptions},
    ui_authoring,
    workbench_inspector::{PropertyState, inspector_identity, inspector_scroll, property_row},
};

#[cfg(test)]
mod tests;

impl Editor {
    pub(in crate::editor) fn following_live_scene(&self) -> bool {
        self.play.active()
            && !self
                .play
                .authored_observation
                .as_ref()
                .is_some_and(|observation| observation.visible)
    }

    pub(in crate::editor) fn follow_live_scene_checkbox(&mut self, ui: &mut egui::Ui) {
        let action = crate::editor::actions::FOLLOW_LIVE_SCENE;
        let mut follow = self.following_live_scene();
        let reason = self.action_unavailable(action);
        let response = ui.add_enabled(
            reason.is_none(),
            egui::Checkbox::new(&mut follow, "Follow live scene"),
        );
        if let Some(reason) = reason {
            response.on_disabled_hover_text(reason);
        } else if response
            .on_hover_text("Show the running scene in Hierarchy and Inspector. Clear to inspect the authored scene during Play.")
            .changed()
            && let Err(error) = self.invoke_action(action, None)
        {
            self.error = Some(format!("{error:#}"));
        }
    }

    pub(in crate::editor) fn toggle_follow_live_scene(&mut self) {
        if let Some(observation) = &mut self.play.authored_observation {
            observation.visible = !observation.visible;
            return;
        }
        let entities = super::super::scene_entities(&self.session, &self.selected);
        let hierarchy = entities.map_or_else(EntityEditor::default, |entities| {
            self.authored_hierarchy().play_view(entities)
        });
        self.play.authored_observation = Some(AuthoredObservation {
            hierarchy: Box::new(hierarchy),
            visible: true,
        });
    }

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
        if let Some(hierarchy) = self
            .play
            .authored_observation
            .as_mut()
            .and_then(AuthoredObservation::visible_hierarchy)
        {
            let project = self.session.project();
            let Ok(index) = project.scene_index(Some(&self.selected)) else {
                return;
            };
            let scene = &project.scenes[index];
            ui.strong(&scene.title);
            PropertyState::Authored.show(ui);
            if let Some(entities) = scene.entities() {
                let action = hierarchy.browser_with_widgets(
                    ui,
                    &scene.id,
                    entities,
                    None,
                    None,
                    HierarchyOptions {
                        definition: Some(scene),
                        ..Default::default()
                    },
                );
                if matches!(action, Some(HierarchyAction::SelectionChanged)) {
                    Self::request_ui_inspector(ui.ctx());
                }
            }
            return;
        }
        self.prepare_play_hierarchy();
        let Some(play) = self.play.session.as_mut() else {
            return;
        };
        let project = self.session.project();
        let scene = &project.scenes[play.scene];
        ui.strong(&scene.title).on_hover_text(&scene.id);
        PropertyState::Live.show(ui);
        let Some(entities) = scene.entities() else {
            ui.weak("This scene has no authored entities.");
            return;
        };
        if let Err(error) = play.renderer.refresh_runtime_hud(project) {
            self.error = Some(format!("Inspect live HUD: {error:#}"));
        }
        let widgets = play.renderer.menu().and_then(|menu| {
            ui_authoring::live_hierarchy_widgets(
                &self.session,
                &scene.id,
                self.assets.textures(),
                menu.ui(),
            )
        });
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
                definition: Some(scene),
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
        PropertyState::Live.show(ui);
        let selection = self.inspected_hierarchy().selected();
        let spawned = play.spawned_hierarchy.selected().map(|row| row.entity);
        let height = ui.available_height();
        let limit = if spawned.is_some() {
            height
        } else {
            height * 0.6
        };
        let show_authored = inspector_scroll(ui, limit)
            .id_salt(("live-details", play.scene, selection, spawned))
            .auto_shrink([false, true])
            .show(ui, |ui| self.live_inspector_details(ui, play))
            .inner;
        ui.separator();
        if show_authored {
            PropertyState::Authored.show(ui);
        }
    }

    fn live_inspector_details(&self, ui: &mut egui::Ui, play: &super::Session) -> bool {
        if let Some(entity) = play.spawned_hierarchy.selected() {
            let instance = format!("Spawned prefab instance #{}", entity.instance);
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
                        direct_clip_rows(ui, "Current clip", "Clip progress", clip, None);
                    });
            }
            return false;
        }
        let scene = &self.session.project().scenes[play.scene];
        let hierarchy = self.inspected_hierarchy();
        let world = scene.entities();
        let entity = world.and_then(|scene| hierarchy.selected_entity(scene));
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
                if let Some([x, y, z]) = play.renderer.runtime_local_translation(&entity.id) {
                    property_row(ui, "Local position", |ui, label| {
                        ui.label(format!("{x:.2}, {y:.2}, {z:.2}"))
                            .labelled_by(label)
                            .on_hover_text(
                                "X, Y and Z relative to the parent at the latest simulation step.",
                            );
                    });
                }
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
                let player = world
                    .and_then(|world| world.character.as_ref())
                    .filter(|character| {
                        character.locomotion.as_ref().is_some_and(|settings| {
                            character.actor == entity.id || settings.visual == entity.id
                        })
                    });
                let locomotion =
                    player.and_then(|_| play.renderer.character_snapshot()?.locomotion);
                if let Some(locomotion) = locomotion {
                    locomotion_rows(ui, locomotion);
                } else {
                    let machine = play.renderer.inspect_animation_machine_with_inputs(
                        &entity.id,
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
                            .inspect_placed_direct_clips(&entity.id, |clip, blend| {
                                direct_clip_rows(
                                    ui,
                                    "Current clip",
                                    "Clip progress",
                                    clip,
                                    blend.as_ref().map(|(_, weight)| 1.0 - weight),
                                );
                                if let Some((clip, weight)) = blend {
                                    direct_clip_rows(
                                        ui,
                                        "Blend clip",
                                        "Blend clip progress",
                                        clip,
                                        Some(weight),
                                    );
                                }
                            });
                    }
                }
                if let Some((state, ticks)) = play.renderer.behavior_machine_status(&entity.id) {
                    property_row(ui, "Gameplay state", |ui, label| {
                        ui.label(format!("{state} ({ticks} ticks)"))
                            .labelled_by(label);
                    });
                }
            }
        } else {
            ui.heading(&scene.title);
        }
        entity.is_some() || scene.id == self.selected
    }
}

fn direct_clip_rows(
    ui: &mut egui::Ui,
    title: &str,
    progress_title: &str,
    clip: DirectClipSnapshot<'_>,
    weight: Option<f32>,
) {
    property_row(ui, title, |ui, label| {
        let text = match clip.name {
            Some(name) => format!("{name} ({:.2} s)", clip.seconds),
            None => format!("Clip {} ({:.2} s)", clip.index + 1, clip.seconds),
        };
        ui.label(text).labelled_by(label);
        if let Some(weight) = weight {
            ui.label(format!("{:.0}%", weight * 100.0))
                .labelled_by(label);
        }
    });
    clip_progress(ui, progress_title, clip.progress);
}

fn locomotion_rows(ui: &mut egui::Ui, snapshot: LocomotionSnapshot<'_>) {
    let jump = snapshot.jump.map(|sample| (sample.clip, sample.weight));
    let fall = snapshot.fall.map(|sample| (sample.clip, sample.weight));
    let base =
        1.0 - jump.map_or(0.0, |(_, weight)| weight) - fall.map_or(0.0, |(_, weight)| weight);
    let clips = [
        Some((snapshot.idle, base * (1.0 - snapshot.walk_weight))),
        Some((snapshot.walk, base * snapshot.walk_weight)),
        jump,
        fall,
    ];
    property_row(ui, "Active animation", |ui, label| {
        for (name, weight) in clips
            .into_iter()
            .flatten()
            .filter(|(_, weight)| *weight >= 0.005)
        {
            ui.label(format!("{name} {:.0}%", weight * 100.0))
                .labelled_by(label);
        }
    });
}

fn animation_rows<'a>(
    ui: &mut egui::Ui,
    snapshot: AnimationMachineSnapshot<'_>,
    inputs: impl Iterator<Item = (&'a str, AnimationInputValue)>,
) {
    property_row(ui, "Current state", |ui, label| {
        ui.label(format!("{} ({:.2} s)", snapshot.state, snapshot.seconds))
            .labelled_by(label);
    });
    clip_progress(ui, "Clip progress", snapshot.clip_progress);
    if let Some(previous) = snapshot.previous {
        property_row(ui, "Active transition", |ui, label| {
            ui.label(format!(
                "{previous} to {} ({:.0}%)",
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

fn clip_progress(ui: &mut egui::Ui, title: &str, progress: f32) {
    property_row(ui, title, |ui, label| {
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
            direction,
            horizontal_speed,
            vertical_speed,
        } => {
            let contact = match (grounded, auto_stepping) {
                (true, false) => "Grounded",
                (false, false) => "Airborne",
                (true, true) => "Grounded (Autostep)",
                (false, true) => "Airborne (Autostep)",
            };
            property_row(ui, "Ground contact", |ui, label| {
                ui.label(contact).labelled_by(label);
            });
            speed_row(ui, "Horizontal speed", horizontal_speed, "m/s");
            speed_row(ui, "Vertical speed", vertical_speed, "m/s");
            property_row(ui, "Movement direction", |ui, label| {
                ui.label(direction.map_or("None", |value| value.label()))
                    .labelled_by(label);
            });
        }
        AnimationControllerSample::Planar { speed } => {
            speed_row(ui, "Movement speed", speed, "units/s");
        }
    }
}
