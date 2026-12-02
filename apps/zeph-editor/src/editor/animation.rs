use std::sync::Arc;

use anyhow::{Context, Result};
use eframe::egui;
use serde_json::{Value, json};
use zeph_asset::{AssetId, SkinAsset};
use zeph_render::{
    AnimationEventSnapshot, AnimationMarker, AnimationParticleBurst, AnimationPlayback,
    EntityVisual, MAX_ANIMATION_MARKERS, Scene, editing::EditCommand,
};

use super::{
    Editor, actions::PLAY_START, assets::AssetSceneAction, dock_drag, particles,
    workbench_inspector::property_row,
};

pub(super) const CREATE_SKINNED_SCENE: &str = "create_skinned_scene";
pub(super) const SET_ANIMATION_PLAYBACK: &str = "set_animation_playback";
pub(super) const SET_ANIMATION_MARKERS: &str = "set_animation_markers";

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(super) struct DraggedAnimationGraph {
    pub id: AssetId,
    pub scope: Arc<()>,
}

#[derive(Clone)]
pub(super) struct DraggedBehaviorGraph {
    pub id: AssetId,
    pub scope: Arc<()>,
}

impl Editor {
    fn animation_scene(&self) -> Option<&Scene> {
        let project = self.session.project();
        let index = project.scene_index(Some(&self.selected)).ok()?;
        project.scenes.get(index)
    }

    pub(super) fn animation_playback(&self) -> Option<AnimationPlayback> {
        self.animation_scene()?.animation_playback()
    }

    pub(super) fn animation_markers(&self) -> Option<&[AnimationMarker]> {
        self.animation_scene()?.animation_markers()
    }

    fn animation_events(&self) -> Option<AnimationEventSnapshot<'_>> {
        self.play.session.as_ref()?.renderer.animation_events()
    }

    pub(super) fn inspect_animation(&self) -> Option<Value> {
        let scene = self.animation_scene()?;
        let id = scene.skin_id()?;
        let asset = self.session.project().animation_asset(id)?;
        let clips: Vec<_> = asset
            .clips()
            .iter()
            .enumerate()
            .map(|(index, clip)| {
                json!({
                    "index": index,
                    "name": clip_label(asset, index),
                    "duration": clip.duration,
                    "duration_ms": duration_ms(clip.duration),
                })
            })
            .collect();
        let joints: Vec<_> = (0..asset.joints().len())
            .map(|index| json!({"index": index, "name": joint_label(index)}))
            .collect();
        Some(json!({
            "asset": id,
            "playback": scene.animation_playback()?,
            "clips": clips,
            "joints": joints,
            "markers": scene.animation_markers()?,
            "events": self.animation_events(),
        }))
    }

    pub(super) fn skinned_scene_defaults(&self) -> Result<(String, String, &AssetId)> {
        let asset = self
            .assets
            .selected_animation()
            .context("Select a cooked animation in Assets")?;
        let scenes = &self.session.project().scenes;
        let (number, id) = (1..=scenes.len() + 1)
            .map(|number| (number, format!("animation-{number}")))
            .find(|(_, id)| scenes.iter().all(|scene| scene.id != *id))
            .context("No unused scene ID")?;
        Ok((id, format!("Animation {number}"), asset))
    }

    pub(super) fn assets_panel(&mut self, ui: &mut egui::Ui) -> bool {
        let editable = self.scene_navigation_enabled();
        self.animation_graph_assets(ui, editable);
        let assign = self.behavior_graph_assets(ui, editable);
        let can_place = self.can_place_asset();
        let sprite_placement_disabled = self.sprite_placement_disabled();
        let show_thumbnails = !self.extensions.current().hide_asset_thumbnails;
        self.project_shader_assets(ui);
        match self.assets.show_with_scene_creation(
            ui,
            editable,
            can_place,
            sprite_placement_disabled,
            show_thumbnails,
        ) {
            Some(AssetSceneAction::Place(asset)) => {
                if let Err(error) = self.place_asset_at_view(&asset) {
                    self.error = Some(format!("Add asset to scene: {error:#}"));
                }
            }
            Some(AssetSceneAction::CreateSkinnedScene) => match self.skinned_scene_defaults() {
                Ok((id, title, asset)) => self.execute(EditCommand::CreateSkinnedScene {
                    id,
                    title,
                    asset: asset.clone(),
                    playback: AnimationPlayback::default(),
                }),
                Err(error) => self.error = Some(format!("{error:#}")),
            },
            None => {}
        }
        assign.is_some_and(|id| self.begin_behavior_graph_binding(id))
    }

    fn animation_graph_assets(&self, ui: &mut egui::Ui, editable: bool) {
        let graphs = self.session.project().animation_graphs();
        if graphs.is_empty() {
            return;
        }
        let scope = self.entities.drag_scope();
        ui.collapsing("Animation Graphs", |ui| {
            ui.add_enabled_ui(editable, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for id in graphs.keys() {
                            let label = id
                                .as_str()
                                .strip_prefix("animation-graph/")
                                .unwrap_or(id.as_str());
                            let payload = || DraggedAnimationGraph {
                                id: id.clone(),
                                scope: Arc::clone(&scope),
                            };
                            let response = ui
                                .dnd_drag_source(ui.id().with(id), payload(), |ui| ui.label(label))
                                .response
                                .on_hover_text(id.as_str());
                            dock_drag::register(&response, || {
                                dock_drag::Payload::AnimationGraph(payload())
                            });
                        }
                    });
            });
        });
    }

    fn behavior_graph_assets(&self, ui: &mut egui::Ui, editable: bool) -> Option<AssetId> {
        let graphs = self.session.project().behavior_graphs();
        if graphs.is_empty() {
            return None;
        }
        let scope = self.entities.drag_scope();
        let can_assign = editable && self.can_begin_behavior_graph_binding();
        let mut assign = None;
        ui.collapsing("Gameplay Graphs", |ui| {
            ui.add_enabled_ui(editable, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for id in graphs.keys() {
                            ui.horizontal_wrapped(|ui| {
                                let label = id
                                    .as_str()
                                    .strip_prefix("behavior-graph/")
                                    .unwrap_or(id.as_str());
                                let payload = || DraggedBehaviorGraph {
                                    id: id.clone(),
                                    scope: Arc::clone(&scope),
                                };
                                let response = ui
                                    .dnd_drag_source(ui.id().with(id), payload(), |ui| {
                                        ui.label(label)
                                    })
                                    .response
                                    .on_hover_text(id.as_str());
                                dock_drag::register(&response, || {
                                    dock_drag::Payload::BehaviorGraph(payload())
                                });
                                if ui
                                    .add_enabled(
                                        can_assign,
                                        egui::Button::new("Assign to selected"),
                                    )
                                    .clicked()
                                {
                                    assign = Some(id.clone());
                                }
                            });
                        }
                    });
            });
        });
        assign
    }

    pub(super) fn animation_settings(&mut self, ui: &mut egui::Ui) {
        let project = self.session.project();
        let Some(scene) = self.animation_scene() else {
            return;
        };
        let Some(current) = scene.animation_playback() else {
            return;
        };
        let Some(asset) = scene.skin_id().and_then(|id| project.animation_asset(id)) else {
            return;
        };
        let draft = self
            .animation_draft
            .value(&self.selected, self.session.revision(), || current);
        let editable = !self.session.has_active_transaction();
        let mut apply = None;
        let mut play = false;
        egui::CollapsingHeader::new("Animation playback")
            .default_open(true)
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    apply = edit_playback(ui, asset, current, draft, false);
                    play = ui
                        .add_enabled(*draft == current, egui::Button::new("Preview in Play"))
                        .clicked();
                });
            });
        if let Some(playback) = apply {
            self.execute(EditCommand::SetAnimationPlayback {
                scene: self.selected.clone(),
                playback,
            });
        }
        if play && let Err(error) = self.invoke_action(PLAY_START, None) {
            self.error = Some(format!("{error:#}"));
        }
    }

    pub(super) fn animation_marker_settings(&mut self, ui: &mut egui::Ui) {
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let scene = &project.scenes[index];
        let Some(current) = scene.animation_markers() else {
            return;
        };
        let Some(playback) = scene.animation_playback() else {
            return;
        };
        let Some(asset) = scene.skin_id().and_then(|id| project.animation_asset(id)) else {
            return;
        };
        let draft =
            self.animation_marker_draft
                .value(&self.selected, self.session.revision(), || current.to_vec());
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let apply = marker_settings(ui, asset, playback.clip, current, draft, editable);
        if apply {
            let markers = draft.clone();
            self.execute(EditCommand::SetAnimationMarkers {
                scene: self.selected.clone(),
                markers,
            });
        }
    }

    pub(super) fn animation_event_log(&self, ui: &mut egui::Ui) {
        let Some(play) = self.play.session.as_ref() else {
            return;
        };
        let project = self.session.project();
        let definition = &project.scenes[play.scene];
        if let Some(events) = play.renderer.entity_animation_events() {
            let scene = definition.entities();
            egui::CollapsingHeader::new("Animation events")
                .default_open(true)
                .show(ui, |ui| {
                    for track in events.tracks {
                        let entity = scene.and_then(|scene| {
                            scene
                                .entities
                                .iter()
                                .find(|entity| entity.id == track.entity)
                        });
                        let asset = entity
                            .and_then(|entity| match &entity.visual {
                                Some(EntityVisual::Skinned { asset, .. }) => Some(asset),
                                _ => None,
                            })
                            .and_then(|id| project.animation_asset(id));
                        ui.push_id(track.entity, |ui| {
                            egui::CollapsingHeader::new(track.entity)
                                .default_open(true)
                                .show(ui, |ui| show_event_history(ui, asset, &track.events));
                        });
                    }
                });
            ui.separator();
            return;
        }
        let Some(events) = self.animation_events() else {
            return;
        };
        let Some(asset) = definition
            .skin_id()
            .and_then(|id| project.animation_asset(id))
        else {
            return;
        };
        egui::CollapsingHeader::new("Animation events")
            .default_open(true)
            .show(ui, |ui| show_event_history(ui, Some(asset), &events));
        ui.separator();
    }
}

fn show_event_history(
    ui: &mut egui::Ui,
    asset: Option<&SkinAsset>,
    events: &AnimationEventSnapshot<'_>,
) {
    if let Some(bursts) = &events.bursts {
        ui.label(format!(
            "Burst particles: {} spawned, {} active, {} dropped",
            bursts.spawned, bursts.active, bursts.dropped,
        ));
    }
    if events.recent.is_empty() {
        ui.weak("No animation events yet.");
        return;
    }
    ui.label(format!("{} emitted", events.emitted));
    for event in events.recent.iter().rev() {
        let index = usize::from(event.marker.clip);
        let clip = asset.map_or_else(
            || format!("Clip {}", index + 1),
            |asset| clip_label(asset, index),
        );
        ui.label(format!(
            "{}: {} at {} ms (tick {}, cycle {})",
            event.marker.name, clip, event.marker.time_ms, event.tick, event.cycle,
        ));
    }
}

pub(super) fn marker_settings(
    ui: &mut egui::Ui,
    asset: &SkinAsset,
    primary: u16,
    current: &[AnimationMarker],
    draft: &mut Vec<AnimationMarker>,
    editable: bool,
) -> bool {
    egui::CollapsingHeader::new("Animation markers")
        .default_open(true)
        .show(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                if let Some(index) = edit_markers(ui, asset, draft) {
                    draft.remove(index);
                }
                ui.horizontal_wrapped(|ui| {
                    let new_marker = next_marker(asset, primary, draft);
                    if ui
                        .add_enabled(new_marker.is_some(), egui::Button::new("Add marker"))
                        .clicked()
                        && let Some(marker) = new_marker
                    {
                        draft.push(marker);
                    }
                    ui.add_enabled(draft != current, egui::Button::new("Apply markers"))
                        .clicked()
                })
                .inner
            })
            .inner
        })
        .body_returned
        .unwrap_or_default()
}

fn clip_label(asset: &SkinAsset, index: usize) -> String {
    asset
        .clip_name(index)
        .map_or_else(|| format!("Clip {}", index + 1), str::to_owned)
}

fn joint_label(index: usize) -> String {
    format!("Joint {index}")
}

fn duration_ms(duration: f32) -> u32 {
    (f64::from(duration) * 1000.0).floor() as u32
}

fn edit_markers(
    ui: &mut egui::Ui,
    asset: &SkinAsset,
    markers: &mut [AnimationMarker],
) -> Option<usize> {
    let mut remove = None;
    for (row, marker) in markers.iter_mut().enumerate() {
        ui.push_id(row, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut marker.name)
                        .hint_text("Name")
                        .char_limit(48)
                        .desired_width(120.0),
                )
                .on_hover_text("Use letters, digits, dashes, or underscores.");
                if ui.button("Remove").clicked() {
                    remove = Some(row);
                }
            });
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("marker_clip")
                    .truncate()
                    .selected_text(clip_label(asset, usize::from(marker.clip)))
                    .show_ui(ui, |ui| {
                        for (index, clip) in asset.clips().iter().enumerate() {
                            if duration_ms(clip.duration) != 0 {
                                ui.selectable_value(
                                    &mut marker.clip,
                                    index as u16,
                                    clip_label(asset, index),
                                );
                            }
                        }
                    });
                let clip = &asset.clips()[usize::from(marker.clip)];
                ui.add(
                    egui::DragValue::new(&mut marker.time_ms)
                        .range(1..=duration_ms(clip.duration))
                        .suffix(" ms"),
                )
                .on_hover_text("Time within the selected clip.");
            });
            let mut burst_enabled = marker.burst.is_some();
            if ui.checkbox(&mut burst_enabled, "Particle burst").changed() {
                marker.burst = burst_enabled.then(AnimationParticleBurst::default);
            }
            if let Some(burst) = &mut marker.burst {
                ui.collapsing("Burst settings", |ui| edit_burst(ui, asset, burst));
            }
            ui.separator();
        });
    }
    remove
}

fn edit_burst(ui: &mut egui::Ui, asset: &SkinAsset, burst: &mut AnimationParticleBurst) {
    egui::ComboBox::from_label("Joint")
        .truncate()
        .selected_text(joint_label(usize::from(burst.joint)))
        .show_ui(ui, |ui| {
            for index in 0..asset.joints().len() {
                ui.selectable_value(&mut burst.joint, index as u16, joint_label(index));
            }
        });
    particles::field(
        ui,
        "Count",
        egui::DragValue::new(&mut burst.count).range(1..=64),
    );
    particles::field(
        ui,
        "Lifetime",
        egui::DragValue::new(&mut burst.lifetime_ticks)
            .range(1..=600)
            .suffix(" ticks"),
    );
    particles::field(
        ui,
        "Speed",
        egui::DragValue::new(&mut burst.speed)
            .range(0.0..=16.0)
            .speed(0.05),
    );
    particles::field(
        ui,
        "Size",
        egui::DragValue::new(&mut burst.size)
            .range(0.005..=2.0)
            .speed(0.005),
    );
    particles::rgba(ui, "Color (linear RGBA)", &mut burst.color);
}

fn next_marker(
    asset: &SkinAsset,
    primary: u16,
    markers: &[AnimationMarker],
) -> Option<AnimationMarker> {
    if markers.len() >= MAX_ANIMATION_MARKERS {
        return None;
    }
    let remaining = (0..asset.clips().len() as u16).filter(|index| *index != primary);
    for clip in std::iter::once(primary).chain(remaining) {
        let duration = duration_ms(asset.clips()[usize::from(clip)].duration);
        if let Some(time_ms) = (1..=duration).find(|time| {
            !markers
                .iter()
                .any(|marker| marker.clip == clip && marker.time_ms == *time)
        }) {
            return Some(AnimationMarker {
                clip,
                time_ms,
                name: "marker".into(),
                burst: None,
            });
        }
    }
    None
}

pub(super) fn edit_playback(
    ui: &mut egui::Ui,
    asset: &SkinAsset,
    current: AnimationPlayback,
    draft: &mut AnimationPlayback,
    mixed: bool,
) -> Option<AnimationPlayback> {
    let active = ui.input(|input| input.focused);
    let escape = ui.input(|input| input.key_pressed(egui::Key::Escape));
    let pointer_held = ui.input(|input| input.pointer.primary_down());
    let cancel_id = ui.make_persistent_id("cancel-playback-drag");
    let cancelled = escape || ui.data(|data| data.get_temp::<bool>(cancel_id).unwrap_or_default());
    ui.data_mut(|data| data.insert_temp(cancel_id, cancelled && pointer_held));
    let indexes = 0..asset.clips().len() as u16;
    let selected_clip = egui::ComboBox::from_label("Clip")
        .truncate()
        .selected_text(clip_label(asset, usize::from(draft.clip)))
        .show_ui(ui, |ui| {
            let mut selected = false;
            for index in indexes.clone() {
                selected |= ui
                    .selectable_value(
                        &mut draft.clip,
                        index,
                        clip_label(asset, usize::from(index)),
                    )
                    .clicked();
            }
            selected
        })
        .inner
        .unwrap_or_default();
    if let Some(clip) = asset.clips().get(usize::from(draft.clip)) {
        ui.weak(format!("{:.2} s", clip.duration));
    }
    let selected_blend = egui::ComboBox::from_label("Blend to")
        .truncate()
        .selected_text(draft.blend_to.map_or_else(
            || "None".to_owned(),
            |index| clip_label(asset, usize::from(index)),
        ))
        .show_ui(ui, |ui| {
            let mut selected = ui
                .selectable_value(&mut draft.blend_to, None, "None")
                .clicked();
            if selected {
                draft.blend_weight = 0.0;
            }
            for index in indexes {
                selected |= ui
                    .selectable_value(
                        &mut draft.blend_to,
                        Some(index),
                        clip_label(asset, usize::from(index)),
                    )
                    .clicked();
            }
            selected
        })
        .inner
        .unwrap_or_default();
    let blend = ui
        .add_enabled_ui(draft.blend_to.is_some(), |ui| {
            playback_number(ui, "Blend weight", &mut draft.blend_weight, 1.0, "")
        })
        .inner;
    let speed = playback_number(ui, "Speed", &mut draft.speed, 8.0, "×");
    ui.checkbox(&mut draft.looping, "Loop clips");
    if cancelled || !active {
        *draft = current;
        return None;
    }
    let pending = [blend, speed]
        .into_iter()
        .any(|response| response.enabled() && (response.dragged() || response.has_focus()));
    (ui.is_enabled()
        && !pending
        && (*draft != current || mixed && (selected_clip || selected_blend)))
        .then_some(*draft)
}

fn playback_number(
    ui: &mut egui::Ui,
    title: &str,
    value: &mut f32,
    maximum: f32,
    suffix: &str,
) -> egui::Response {
    property_row(ui, title, |ui, label| {
        let drag = egui::DragValue::new(value)
            .range(0.0..=maximum)
            .speed(0.01)
            .suffix(suffix);
        let id = ui.next_auto_id();
        let drag = if ui.memory(|memory| memory.has_focus(id)) {
            drag.custom_formatter(|value, _| (value as f32).to_string())
        } else {
            drag
        };
        ui.add(drag).labelled_by(label)
    })
}
