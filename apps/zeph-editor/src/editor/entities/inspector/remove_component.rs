use std::collections::{BTreeMap, HashSet};

use eframe::egui;
use zeph_render::{
    CharacterSettings, LocalLight, Project, Scene, SceneCameras,
    components::{ANIMATION_STATE_MACHINE_ID, SPRITE_ANIMATION_ID},
    editing::{EditCommand, EntityPropertyEdit},
};

use super::SelectionView;
use crate::editor::{scene_cameras, workbench_inspector::inspector_button_width};

const LABEL: &str = "Remove Component";

pub(super) fn button_width(ui: &egui::Ui) -> f32 {
    inspector_button_width(ui, LABEL)
}

pub(super) fn show<'a>(
    ui: &mut egui::Ui,
    editable: bool,
    project: Option<&Project>,
    selection: impl FnOnce() -> Option<SelectionView<'a>>,
) -> Option<EditCommand> {
    let response = ui.add_enabled_ui(editable, |ui| {
        ui.menu_button(LABEL, |ui| {
            let selection = selection()?;
            let definition = project.and_then(|project| {
                project
                    .scene_index(Some(selection.scene))
                    .ok()
                    .map(|index| &project.scenes[index])
            });
            let choices = choices(&selection, definition);
            if choices.is_empty() {
                ui.label("No removable components on the selection.");
                return None;
            }
            egui::ScrollArea::vertical()
                .max_height(380.0)
                .show(ui, |ui| {
                    choices.into_iter().enumerate().find_map(|(index, choice)| {
                        let button = ui
                            .push_id(index, |ui| {
                                ui.add_enabled(
                                    choice.reason.is_none(),
                                    egui::Button::new(choice.label),
                                )
                            })
                            .inner;
                        if button
                            .on_disabled_hover_text(choice.reason.unwrap_or_default())
                            .clicked()
                        {
                            ui.close();
                            Some(choice.removal.command(selection.scene))
                        } else {
                            None
                        }
                    })
                })
                .inner
        })
    });
    response.inner.inner.flatten()
}

struct Choice<'a> {
    label: String,
    removal: Removal<'a>,
    reason: Option<&'static str>,
}

enum Removal<'a> {
    Registered {
        component: &'a str,
        entities: Vec<String>,
    },
    CharacterController,
    CharacterCollider(&'a CharacterSettings, usize),
    ParticleEmitter(&'a str),
    Camera(&'a SceneCameras, &'a str),
    Light(&'a [LocalLight], usize),
}

impl Removal<'_> {
    fn command(self, scene: &str) -> EditCommand {
        let scene = scene.to_owned();
        match self {
            Self::Registered {
                component,
                entities,
            } => EditCommand::SetEntityProperty {
                scene,
                entities,
                property: EntityPropertyEdit::ComponentPresence {
                    component: component.to_owned(),
                    present: false,
                },
            },
            Self::CharacterController => EditCommand::SetCharacter {
                scene,
                character: None,
            },
            Self::CharacterCollider(controller, index) => {
                let mut character = Box::new(controller.clone());
                character.colliders.remove(index);
                EditCommand::SetCharacter {
                    scene,
                    character: Some(character),
                }
            }
            Self::ParticleEmitter(id) => EditCommand::SetParticleEmitter {
                scene,
                entity: id.to_owned(),
                emitter: None,
            },
            Self::Camera(current, id) => {
                let mut cameras = current.clone();
                scene_cameras::remove_view(&mut cameras, id);
                EditCommand::SetSceneCameras { scene, cameras }
            }
            Self::Light(current, index) => {
                let mut lights = current.to_vec();
                lights.remove(index);
                EditCommand::SetLocalLights { scene, lights }
            }
        }
    }
}

fn choices<'a>(selection: &SelectionView<'a>, definition: Option<&'a Scene>) -> Vec<Choice<'a>> {
    let mut attached = BTreeMap::<_, (_, Vec<_>, _)>::new();
    for entity in &selection.entities {
        for record in entity.components.iter() {
            let (label, entities, dependency) = attached.entry(record.id()).or_insert_with(|| {
                (
                    record
                        .descriptor()
                        .map_or(record.id(), |descriptor| descriptor.label),
                    Vec::new(),
                    false,
                )
            });
            if let Some(descriptor) = record.descriptor() {
                *label = descriptor.label;
            }
            entities.push(entity.id.clone());
            *dependency |= record.id() == SPRITE_ANIMATION_ID
                && entity.components.get(ANIMATION_STATE_MACHINE_ID).is_some();
        }
    }
    let mut choices: Vec<_> = attached
        .into_iter()
        .map(|(component, (label, entities, dependency))| {
            let label = if selection.entities.len() == 1 {
                label.to_owned()
            } else {
                format!("{label} ({})", entities.len())
            };
            Choice {
                label,
                removal: Removal::Registered {
                    component,
                    entities,
                },
                reason: dependency.then_some("Remove the Animation State Machine first."),
            }
        })
        .collect();
    let selected: HashSet<_> = selection
        .entities
        .iter()
        .map(|entity| entity.id.as_str())
        .collect();
    let mut add = |label: String, removal| {
        choices.push(Choice {
            label,
            removal,
            reason: None,
        });
    };
    if let Some(controller) = &selection.authored.character {
        if selected.contains(controller.actor.as_str()) {
            add("Character Controller".into(), Removal::CharacterController);
        }
        for (index, collider) in controller.colliders.iter().enumerate() {
            if !selected.contains(collider.entity.as_str()) {
                continue;
            }
            let label = if collider.trigger {
                "Character Trigger"
            } else {
                "Character Collider"
            };
            add(
                attachment_label(selection, label, &collider.entity),
                Removal::CharacterCollider(controller, index),
            );
        }
    }
    for entity in &selection.entities {
        let id = &entity.id;
        if selection.authored.particle_emitter(id).is_some() {
            add(
                attachment_label(selection, "Particle Emitter", id),
                Removal::ParticleEmitter(id),
            );
        }
    }
    if let Some(definition) = definition {
        for view in &definition.cameras.views {
            let Some(id) = view
                .attached_to
                .as_deref()
                .filter(|id| selected.contains(id))
            else {
                continue;
            };
            add(
                attachment_label(selection, &format!("Camera · {}", view.name), id),
                Removal::Camera(&definition.cameras, &view.id),
            );
        }
        let lights = definition.local_lights().unwrap_or_default();
        for (index, light) in lights.iter().enumerate() {
            let Some(id) = light
                .attached_to
                .as_deref()
                .filter(|id| selected.contains(id))
            else {
                continue;
            };
            add(
                attachment_label(selection, &format!("Light · {}", light.name), id),
                Removal::Light(lights, index),
            );
        }
    }
    choices.sort_by(|a, b| a.label.cmp(&b.label));
    choices
}

fn attachment_label(selection: &SelectionView<'_>, label: &str, id: &str) -> String {
    if selection.entities.len() == 1 {
        return label.to_owned();
    }
    let name = selection
        .entity(id)
        .map_or(id, |entity| entity.name.as_str());
    format!("{label} ({name})")
}
