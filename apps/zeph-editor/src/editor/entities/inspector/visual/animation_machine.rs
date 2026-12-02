use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use eframe::egui;
use zeph_asset::SkinAsset;
use zeph_input::ActionMap;
#[cfg(test)]
use zeph_render::AnimationTransition;
use zeph_render::{
    AnimationState, AnimationStateMachine, EntityVisual, GameplayValue, LocomotionSettings,
    Project, components::ANIMATION_STATE_MACHINE_ID, editing::EntityPropertyEdit,
};

use super::{AnimationAssets, InspectorEdit, SelectionView, property_row};
use crate::editor::{lighting::Draft, workbench_inspector::property_section};

mod conditions;
mod locomotion;
mod shared;
#[cfg(test)]
mod tests;
mod transitions;

use conditions::{ConditionOptions, Controller};

#[derive(Clone, Copy)]
struct InitialClip<'a> {
    name: &'a str,
    looping: bool,
}

impl InitialClip<'_> {
    fn machine(self) -> AnimationStateMachine {
        let name = "State 1".to_owned();
        AnimationStateMachine {
            initial: name.clone(),
            states: vec![AnimationState {
                name,
                clip: self.name.into(),
                looping: self.looping,
                playback_speed: 1.0,
            }],
            transitions: Vec::new(),
        }
    }
}

struct AvailableClips<'a> {
    choices: Vec<(usize, &'a str)>,
    preferred: Option<&'a str>,
    looping: bool,
}

impl<'a> AvailableClips<'a> {
    fn initial(&self) -> Result<InitialClip<'a>, &'static str> {
        let (_, name) = self
            .choices
            .iter()
            .find(|(_, name)| Some(*name) == self.preferred)
            .or_else(|| self.choices.first())
            .ok_or("Assign an animation with a uniquely named clip to add a state machine.")?;
        Ok(InitialClip {
            name,
            looping: self.looping,
        })
    }
}

#[derive(Clone, Copy)]
pub(in super::super) struct MachineStart<'a>(MachineSource<'a>);

#[derive(Clone, Copy)]
enum MachineSource<'a> {
    Clip(InitialClip<'a>),
    Locomotion {
        settings: &'a LocomotionSettings,
        jump_enabled: bool,
    },
}

impl MachineStart<'_> {
    pub(in super::super) fn replaces_locomotion(self) -> bool {
        matches!(self.0, MachineSource::Locomotion { .. })
    }

    pub(in super::super) fn property(self) -> EntityPropertyEdit {
        match self.0 {
            MachineSource::Clip(clip) => EntityPropertyEdit::AnimationStateMachine {
                value: Some(Box::new(clip.machine())),
            },
            MachineSource::Locomotion {
                settings,
                jump_enabled,
            } => EntityPropertyEdit::ReplaceLocomotionWithAnimationStateMachine {
                value: Box::new(locomotion::editable_graph(settings, jump_enabled)),
            },
        }
    }
}

pub(in super::super) fn machine_start<'a>(
    selection: &SelectionView<'a>,
    project: Option<&'a Project>,
) -> Result<MachineStart<'a>, &'static str> {
    if selection.entities.len() != 1 {
        return Err("Select one animated visual to add an Animation State Machine.");
    }
    let clips = available_clips(selection, project)?;
    if let Some(start) = locomotion_start(selection) {
        return Ok(start);
    }
    Ok(MachineStart(MachineSource::Clip(clips.initial()?)))
}

#[derive(Default)]
pub(super) struct Inspector {
    draft: Draft<MachineDraft>,
    shared: Draft<shared::SourceDraft>,
}

impl Inspector {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        assets: &AnimationAssets<'_>,
        searching: bool,
    ) -> Option<InspectorEdit> {
        if assets.playing {
            return None;
        }
        let entity = selection.active;
        let source = entity.components.animation_state_machine();
        let binding = entity.components.animation_graph_binding();
        let locomotion = locomotion_start(selection);
        property_section(
            ui,
            "Animation State Machine",
            source.is_some()
                || binding.is_some()
                || locomotion.is_some()
                || !assets.project.animation_graphs().is_empty(),
            searching,
            |ui| {
                let clips = match available_clips(selection, Some(assets.project)) {
                    Ok(clips) => clips,
                    Err(reason) => {
                        ui.weak(reason);
                        return None;
                    }
                };
                if let Some(start) = locomotion {
                    ui.weak("Built-in Locomotion is playing this visual. Switch to edit your own states and transitions.");
                    return ui
                        .button("Switch to Animation State Machine")
                        .on_hover_text("Keeps the configured Idle and Walk clips in editable states, and adds assigned airborne clips where applicable.")
                        .clicked()
                        .then(|| InspectorEdit::Apply(selection.edit(start.property())));
                }
                let controller = if matches!(&entity.visual, Some(EntityVisual::Sprite { .. })) {
                    Controller::TopDown2d(
                        selection
                            .authored
                            .animation_2d_controller_for(&entity.id)
                            .is_some(),
                    )
                } else {
                    Controller::Character(
                        selection.authored.animation_controller_applies(&entity.id),
                    )
                };
                let values = assets
                    .project
                    .gameplay_variables_for(Some(selection.authored));
                let options = ConditionOptions {
                    values: &values,
                    input: assets.project.input_map(),
                    controller,
                };
                let shared = self.shared.value(selection.scene, assets.revision, || {
                    shared::SourceDraft::new(binding)
                });
                shared.choose_source(ui, selection, assets.project, &clips.choices);
                if shared.has_binding() || binding.is_some() {
                    return shared.show(ui, selection, assets.project, &clips.choices, &options);
                }
                let Some(source) = source else {
                    return add_inline(ui, selection, &clips);
                };
                let draft = self
                    .draft
                    .value(selection.scene, assets.revision, || source.clone().into());
                let (change, changed) = controls(ui, draft, source, &clips.choices, &options);
                change
                    .map(|value| inline_edit(selection, value))
                    .or_else(|| shared.share_inline(ui, selection, assets.project, !changed))
            },
        )
        .flatten()
    }
}

fn add_inline(
    ui: &mut egui::Ui,
    selection: &SelectionView<'_>,
    clips: &AvailableClips<'_>,
) -> Option<InspectorEdit> {
    let clip = clips
        .initial()
        .inspect_err(|reason| {
            ui.weak(*reason);
        })
        .ok()?;
    if clips.preferred != Some(clip.name) {
        ui.weak("The first uniquely named clip will be used to start the machine.");
    }
    ui.button("Add Animation State Machine")
        .on_hover_text("Create your own states and transitions for this visual.")
        .clicked()
        .then(|| inline_edit(selection, Some(clip.machine())))
}

fn inline_edit(
    selection: &SelectionView<'_>,
    value: Option<AnimationStateMachine>,
) -> InspectorEdit {
    InspectorEdit::Apply(selection.edit(EntityPropertyEdit::AnimationStateMachine {
        value: value.map(Box::new),
    }))
}

fn available_clips<'a>(
    selection: &SelectionView<'a>,
    project: Option<&'a Project>,
) -> Result<AvailableClips<'a>, &'static str> {
    if let Some(reason) = unavailable(selection) {
        return Err(reason);
    }
    let entity = selection.active;
    match &entity.visual {
        Some(EntityVisual::Skinned {
            asset, playback, ..
        }) => {
            let skin = project
                .and_then(|project| project.animation_asset(asset))
                .ok_or("The cooked animation asset is unavailable.")?;
            Ok(AvailableClips {
                choices: named_clips(skin),
                preferred: skin.clip_name(usize::from(playback.clip)),
                looping: playback.looping,
            })
        }
        Some(EntityVisual::Sprite { .. }) => {
            let animation = entity
                .components
                .sprite_animation()
                .ok_or("Apply sprite clips to add a state machine.")?;
            Ok(AvailableClips {
                choices: animation
                    .clips
                    .iter()
                    .enumerate()
                    .map(|(index, clip)| (index, clip.name.as_str()))
                    .collect(),
                preferred: Some(animation.initial.as_str()),
                looping: true,
            })
        }
        _ => Err("Select a skinned visual or a Sprite with animation clips."),
    }
}

fn locomotion_start<'a>(selection: &SelectionView<'a>) -> Option<MachineStart<'a>> {
    let controller = selection.authored.character.as_ref()?;
    let settings = controller.locomotion.as_deref()?;
    (settings.visual == selection.active.id).then_some(MachineStart(MachineSource::Locomotion {
        settings,
        jump_enabled: controller.motor.jump_enabled,
    }))
}

fn unavailable(selection: &SelectionView<'_>) -> Option<&'static str> {
    let entity = selection.active;
    if entity
        .components
        .get(ANIMATION_STATE_MACHINE_ID)
        .is_some_and(|record| record.descriptor().is_none())
    {
        Some("This entity already has an unavailable version of Animation State Machine.")
    } else if selection
        .authored
        .character
        .as_ref()
        .is_some_and(|controller| {
            controller
                .root_motion
                .as_ref()
                .is_some_and(|motion| motion.avatar.as_deref() == Some(entity.id.as_str()))
        })
    {
        Some(
            "Clear the Root motion avatar in Scene Settings → Character to use your own states on this visual.",
        )
    } else if entity.components.shared_visual_source().is_some()
        || entity.components.shared_visual_override().is_some()
    {
        Some("Assign a direct visual to add a state machine.")
    } else if matches!(&entity.visual, Some(EntityVisual::Skinned { markers, .. }) if !markers.is_empty())
    {
        Some("Remove the direct playback markers before adding a state machine.")
    } else {
        None
    }
}

fn named_clips(skin: &SkinAsset) -> Vec<(usize, &str)> {
    let all: Vec<_> = (0..skin.clips().len())
        .filter_map(|index| skin.clip_name(index).map(|name| (index, name)))
        .collect();
    let mut counts = BTreeMap::new();
    for (_, name) in &all {
        *counts.entry(*name).or_insert(0) += 1;
    }
    all.into_iter()
        .filter(|(_, name)| {
            counts[name] == 1
                && !name.trim().is_empty()
                && name.len() <= 255
                && !name.chars().any(char::is_control)
        })
        .collect()
}

struct MachineDraft {
    graph: AnimationStateMachine,
    names: Vec<String>,
    transition_rows: transitions::Rows,
    status: DraftStatus,
}

impl From<AnimationStateMachine> for MachineDraft {
    fn from(graph: AnimationStateMachine) -> Self {
        let transition_rows = transitions::Rows::new(graph.transitions.len());
        let names = graph
            .states
            .iter()
            .map(|state| state.name.clone())
            .collect();
        Self {
            graph,
            names,
            transition_rows,
            status: DraftStatus::default(),
        }
    }
}

impl MachineDraft {
    #[cfg(test)]
    fn new(clip: &str, looping: bool) -> Self {
        Self::from(
            InitialClip {
                name: clip,
                looping,
            }
            .machine(),
        )
    }

    fn add_state(&mut self, clips: Option<&[(usize, &str)]>) {
        let name = (1..)
            .map(|number| format!("State {number}"))
            .find(|name| {
                !self.names.contains(name)
                    && !self.graph.states.iter().any(|state| &state.name == name)
            })
            .expect("finite draft state names");
        let clip = clips.map_or(self.graph.states[0].clip.as_str(), |clips| {
            clips
                .iter()
                .find(|(_, clip)| !self.graph.states.iter().any(|state| state.clip == *clip))
                .unwrap_or(&clips[0])
                .1
        });
        self.graph.states.push(AnimationState {
            name: name.clone(),
            clip: clip.into(),
            looping: true,
            playback_speed: 1.0,
        });
        self.names.push(name);
    }

    fn remove_state(&mut self, index: usize) {
        let state = self.graph.states.remove(index);
        self.names.remove(index);
        for index in (0..self.graph.transitions.len()).rev() {
            let transition = &self.graph.transitions[index];
            if transition.from == state.name || transition.to == state.name {
                self.remove_transition(index);
            }
        }
        if self.graph.initial == state.name {
            self.graph.initial.clone_from(&self.graph.states[0].name);
        }
    }

    fn definition(
        &self,
        clips: &[(usize, &str)],
        values: &BTreeMap<String, GameplayValue>,
        input: &ActionMap,
    ) -> Result<AnimationStateMachine> {
        let graph = self.definition_graph(input)?;
        for state in &graph.states {
            ensure!(
                clips.iter().any(|(_, clip)| *clip == state.clip),
                "Choose a uniquely named clip for state {:?}",
                state.name
            );
        }
        graph.validate_values(values)?;
        Ok(graph)
    }

    fn definition_graph(&self, input: &ActionMap) -> Result<AnimationStateMachine> {
        // Keep references stable while a name is incomplete or temporarily duplicates another name.
        let names: BTreeMap<_, _> = self
            .graph
            .states
            .iter()
            .zip(&self.names)
            .map(|(state, name)| (state.name.as_str(), name))
            .collect();
        let named = |key: &str| {
            names
                .get(key)
                .map_or_else(|| key.to_owned(), |name| (*name).clone())
        };
        let mut graph = self.graph.clone();
        graph.initial = named(&graph.initial);
        for state in &mut graph.states {
            state.name = named(&state.name);
        }
        for transition in &mut graph.transitions {
            transition.from = named(&transition.from);
            transition.to = named(&transition.to);
        }
        graph.validate()?;
        graph.validate_actions(input)?;
        Ok(graph)
    }

    fn state_fields(&mut self, ui: &mut egui::Ui, clips: Option<&[(usize, &str)]>) {
        let mut remove = None;
        let multiple = self.names.len() > 1;
        for (index, (state, name)) in self
            .graph
            .states
            .iter_mut()
            .zip(&mut self.names)
            .enumerate()
        {
            ui.push_id(&state.name, |ui| {
                ui.group(|ui| {
                    property_row(ui, "State name", |ui, label| {
                        ui.text_edit_singleline(name).labelled_by(label);
                    });
                    if let Some(clips) = clips {
                        choose_clip(ui, &mut state.clip, clips);
                    } else {
                        property_row(ui, "Clip slot", |ui, label| {
                            ui.text_edit_singleline(&mut state.clip).labelled_by(label);
                        });
                    }
                    property_row(ui, "Playback speed", |ui, label| {
                        ui.add(
                            egui::DragValue::new(&mut state.playback_speed)
                                .speed(0.01)
                                .update_while_editing(false)
                                .suffix("×")
                                .custom_formatter(|value, _| {
                                    let value = value as f32;
                                    if value == 0.0 || (0.001..10_000.0).contains(&value.abs()) {
                                        value.to_string()
                                    } else {
                                        format!("{value:e}")
                                    }
                                }),
                        )
                        .labelled_by(label);
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut state.looping, "Loop");
                        if ui
                            .add_enabled(multiple, egui::Button::new("Remove state"))
                            .on_hover_text(
                                "Remove this state and its incoming and outgoing transitions.",
                            )
                            .clicked()
                        {
                            remove = Some(index);
                        }
                    });
                });
            });
        }
        if let Some(index) = remove {
            self.remove_state(index);
        }
        if ui
            .add_enabled(
                clips.is_none_or(|clips| !clips.is_empty()),
                egui::Button::new("Add state"),
            )
            .clicked()
        {
            self.add_state(clips);
        }
    }

    fn fields(
        &mut self,
        ui: &mut egui::Ui,
        clips: Option<&[(usize, &str)]>,
        options: &ConditionOptions<'_>,
    ) {
        self.state_fields(ui, clips);
        choose_state(
            ui,
            "Starting state",
            &mut self.graph.initial,
            &self.graph.states,
            &self.names,
        );
        ui.separator();
        self.transition_fields(ui, options, clips.is_none());
    }
}

#[derive(Default, Eq, PartialEq)]
struct DraftStatus {
    changed: bool,
    error: Option<String>,
}

impl DraftStatus {
    fn buttons(&self, ui: &mut egui::Ui, apply: &str, revert: &str) -> (bool, bool) {
        let actions = ui
            .horizontal_wrapped(|ui| {
                (
                    ui.add_enabled(
                        self.changed && self.error.is_none(),
                        egui::Button::new(apply),
                    )
                    .clicked(),
                    ui.add_enabled(self.changed, egui::Button::new(revert))
                        .clicked(),
                )
            })
            .inner;
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        actions
    }

    fn update(
        &mut self,
        ui: &egui::Ui,
        source: &AnimationStateMachine,
        definition: &Result<AnimationStateMachine>,
    ) -> bool {
        let next = match definition {
            Ok(graph) => Self {
                changed: graph != source,
                error: None,
            },
            Err(error) => Self {
                changed: true,
                error: Some(format!("{error:#}")),
            },
        };
        if *self != next {
            *self = next;
            ui.ctx().request_repaint();
        }
        self.changed
    }
}

fn controls(
    ui: &mut egui::Ui,
    draft: &mut MachineDraft,
    source: &AnimationStateMachine,
    clips: &[(usize, &str)],
    options: &ConditionOptions<'_>,
) -> (Option<Option<AnimationStateMachine>>, bool) {
    let (apply, revert) = draft.status.buttons(ui, "Apply state machine", "Revert");
    draft.fields(ui, Some(clips), options);
    if revert {
        *draft = source.clone().into();
        return (None, false);
    }
    let definition = draft.definition(clips, options.values, options.input);
    let changed = draft.status.update(ui, source, &definition);
    let remove = ui
        .small_button("Remove state machine")
        .on_hover_text("Return to direct clip playback.")
        .clicked();
    let change = if apply && changed {
        definition.ok().map(Some)
    } else {
        remove.then_some(None)
    };
    (change, changed)
}

fn choose_clip(ui: &mut egui::Ui, clip: &mut String, clips: &[(usize, &str)]) {
    property_row(ui, "Clip", |ui, label| {
        egui::ComboBox::from_id_salt("clip")
            .truncate()
            .selected_text(clip.as_str())
            .show_ui(ui, |ui| {
                for &(_, choice) in clips {
                    if ui
                        .selectable_label(clip.as_str() == choice, choice)
                        .clicked()
                    {
                        *clip = choice.to_owned();
                    }
                }
            })
            .response
            .labelled_by(label);
    });
}

fn choose_state(
    ui: &mut egui::Ui,
    label: &str,
    key: &mut String,
    states: &[AnimationState],
    names: &[String],
) {
    property_row(ui, label, |ui, label| {
        let options = states.iter().zip(names);
        let selected = options
            .clone()
            .find(|(state, _)| state.name == *key)
            .map_or(key.as_str(), |(_, name)| name.as_str());
        egui::ComboBox::from_id_salt("state")
            .truncate()
            .selected_text(selected)
            .show_ui(ui, |ui| {
                for (state, name) in options {
                    if ui.selectable_label(state.name == *key, name).clicked() {
                        key.clone_from(&state.name);
                    }
                }
            })
            .response
            .labelled_by(label);
    });
}
