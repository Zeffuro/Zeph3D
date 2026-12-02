use eframe::egui;
use zeph_asset::SkinAsset;
use zeph_render::{
    CharacterSettings, Entity, EntityScene, EntityVisual, FootPlacementBinding, FootPlacementJoint,
    FootPlacementSettings, Project,
};

use crate::editor::workbench_inspector::{property_row, property_section};

#[derive(Clone)]
struct JointDraft([Option<u16>; 3]);

#[derive(Clone)]
struct Draft {
    visual: String,
    joints: JointDraft,
}

pub(super) fn keep_binding(config: &mut CharacterSettings) {
    if config.foot_placement.is_none()
        && let Some((visual, joints)) = config.resolved_foot_placement()
    {
        config.set_foot_placement(Some(Box::new(FootPlacementBinding {
            visual: visual.to_owned(),
            joints: joints.clone(),
        })));
    }
}

impl JointDraft {
    fn new(skin: &SkinAsset, current: Option<&FootPlacementSettings>) -> Self {
        let find = |joint: &FootPlacementJoint| {
            joint
                .resolve(skin)
                .and_then(|index| u16::try_from(index).ok())
        };
        Self(match current {
            Some(config) => [
                find(&config.pelvis),
                find(&config.left_ankle),
                find(&config.right_ankle),
            ],
            None => [
                suggest(skin, &["pelvis", "hips"]),
                suggest(skin, &["footl", "leftfoot", "lfoot", "anklel", "leftankle"]),
                suggest(
                    skin,
                    &["footr", "rightfoot", "rfoot", "ankler", "rightankle"],
                ),
            ],
        })
    }

    fn settings(&self, skin: &SkinAsset) -> Option<FootPlacementSettings> {
        let [Some(pelvis), Some(left), Some(right)] = self.0 else {
            return None;
        };
        let config = FootPlacementSettings {
            pelvis: FootPlacementJoint::at(skin, pelvis),
            left_ankle: FootPlacementJoint::at(skin, left),
            right_ankle: FootPlacementJoint::at(skin, right),
        };
        config.validate(skin).is_ok().then_some(config)
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    scene: &EntityScene,
    project: &Project,
    revision: u64,
    config: &mut CharacterSettings,
    searching: bool,
) {
    let actor = config.actor.clone();
    let choices: Vec<_> = scene
        .foot_placement_visual_candidates(&actor)
        .filter_map(|entity| {
            let Some(EntityVisual::Skinned { asset, .. }) = &entity.visual else {
                return None;
            };
            Some((entity, project.animation_asset(asset)?))
        })
        .collect();
    let current = config
        .resolved_foot_placement()
        .map(|(visual, joints)| (visual.to_owned(), joints.clone()));
    if choices.is_empty() && current.is_none() {
        return;
    }

    let key = ui.make_persistent_id("foot-placement");
    property_section(ui, "Foot Placement", false, searching, |ui| {
        if current.is_some() && ui.button("Disable Foot Placement").clicked() {
            config.set_foot_placement(None);
            ui.data_mut(|data| data.remove::<(u64, Draft)>(key));
            return;
        }
        if choices.is_empty() {
            ui.weak("Assign a skinned model to this character.");
            return;
        }
        let previous = ui
            .data(|data| data.get_temp::<(u64, Draft)>(key))
            .filter(|(at, _)| *at == revision);
        let preferred = previous
            .as_ref()
            .map(|(_, draft)| draft.visual.as_str())
            .or_else(|| current.as_ref().map(|(visual, _)| visual.as_str()))
            .or_else(|| {
                config
                    .locomotion
                    .as_ref()
                    .map(|settings| settings.visual.as_str())
            });
        let mut selected = choices
            .iter()
            .position(|(entity, _)| preferred == Some(entity.id.as_str()))
            .or_else(|| {
                choices
                    .iter()
                    .position(|(entity, _)| playback_ready(config, entity))
            })
            .unwrap_or(0);
        property_row(ui, "Skinned visual", |ui, label| {
            egui::ComboBox::from_id_salt(label)
                .selected_text(&choices[selected].0.name)
                .width(ui.available_width())
                .truncate()
                .show_ui(ui, |ui| {
                    for (index, (entity, _)) in choices.iter().enumerate() {
                        ui.selectable_value(&mut selected, index, &entity.name)
                            .on_hover_text(&entity.id);
                    }
                })
                .response
                .labelled_by(label);
        });
        let (entity, skin) = choices[selected];
        let saved_joints = current
            .as_ref()
            .filter(|(visual, _)| *visual == entity.id)
            .map(|(_, joints)| joints);
        let mut draft = previous
            .map(|(_, draft)| draft)
            .filter(|draft| draft.visual == entity.id)
            .unwrap_or_else(|| Draft {
                visual: entity.id.clone(),
                joints: JointDraft::new(skin, saved_joints),
            });
        let ready = playback_ready(config, entity);
        if !ready {
            ui.weak(
                "Set up Locomotion or an Animation State Machine on this visual to use Foot Placement.",
            );
        }
        let mut edited = false;
        for (label, joint) in ["Pelvis joint", "Left ankle", "Right ankle"]
            .into_iter()
            .zip(&mut draft.joints.0)
        {
            edited |= joint_picker(ui, label, skin, joint);
        }
        let joints = draft.joints.settings(skin);
        if joints.is_none() {
            ui.weak("Choose a pelvis and two ankles on separate legs. Each ankle’s parents define the knee and hip.");
        }
        let commit = if saved_joints.is_some() {
            edited
        } else {
            ui.add_enabled(
                ready && joints.is_some(),
                egui::Button::new(if current.is_some() {
                    "Apply Foot Placement"
                } else {
                    "Enable Foot Placement"
                }),
            )
            .clicked()
        };
        if commit && let Some(joints) = joints {
            config.set_foot_placement(Some(Box::new(FootPlacementBinding {
                visual: draft.visual.clone(),
                joints,
            })));
        }
        ui.data_mut(|data| data.insert_temp(key, (revision, draft)));
    });
}

fn playback_ready(config: &CharacterSettings, entity: &Entity) -> bool {
    config
        .locomotion
        .as_ref()
        .is_some_and(|settings| settings.visual == entity.id)
        || entity.components.animation_state_machine().is_some()
        || entity.components.animation_graph_binding().is_some()
}

fn suggest(skin: &SkinAsset, names: &[&str]) -> Option<u16> {
    names.iter().find_map(|&target| {
        let mut matched = (0..skin.joints().len()).filter(|&index| {
            let Some(name) = skin.joint_name(index) else {
                return false;
            };
            let tail = name.rsplit_once(':').map_or(name, |(_, tail)| tail);
            let normalized: String = tail
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|ch| ch.to_ascii_lowercase())
                .collect();
            normalized.strip_prefix("mixamorig").unwrap_or(&normalized) == target
        });
        let index = matched.next()?;
        matched
            .next()
            .is_none()
            .then(|| u16::try_from(index).ok())
            .flatten()
    })
}

fn joint_picker(ui: &mut egui::Ui, title: &str, skin: &SkinAsset, value: &mut Option<u16>) -> bool {
    let before = *value;
    let caption = |index: u16| {
        skin.joint_name(usize::from(index))
            .map_or_else(|| format!("Joint {index}"), str::to_owned)
    };
    property_row(ui, title, |ui, label| {
        egui::ComboBox::from_id_salt(label)
            .selected_text(value.map_or_else(|| "Choose joint".into(), caption))
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                for index in (0..skin.joints().len()).filter_map(|i| u16::try_from(i).ok()) {
                    ui.selectable_value(value, Some(index), caption(index))
                        .on_hover_text(format!("Joint {index}"));
                }
            })
            .response
            .labelled_by(label);
    });
    *value != before
}
