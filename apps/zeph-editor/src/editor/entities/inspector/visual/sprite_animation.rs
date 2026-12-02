use anyhow::{Result, ensure};
use eframe::egui;
use zeph_render::{
    AnimationStateMachine, EntityVisual, SpriteAnimation, SpriteAnimationClip,
    editing::EntityPropertyEdit,
};

use super::{InspectorAssets, InspectorEdit, SelectionView, property_row};
use crate::editor::{lighting::Draft, workbench_inspector::property_section};

mod atlas;
mod frames;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Inspector {
    draft: Draft<Option<ClipDraft>>,
    frames: frames::Editor,
}

impl Inspector {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'_>,
        assets: &InspectorAssets<'_>,
        searching: bool,
    ) -> Option<InspectorEdit> {
        let animation = assets.animation.as_ref()?;
        if animation.playing {
            return None;
        }
        let entity = selection.active;
        let Some(EntityVisual::Sprite { texture, .. }) = &entity.visual else {
            return None;
        };
        let source = entity.components.sprite_animation();
        let machine = animation.project.animation_machine(entity).ok()?;
        let change = property_section(ui, "Sprite Animation", source.is_some(), searching, |ui| {
            if entity.components.shared_visual_source().is_some()
                || entity.components.shared_visual_override().is_some()
            {
                ui.weak("Assign a direct Sprite visual to add sprite animation.");
                return None;
            }
            let Some(size) = animation.project.texture_dimensions(texture) else {
                ui.weak("The cooked texture is unavailable.");
                return None;
            };
            let draft = self.draft.value(selection.scene, animation.revision, || {
                source.map(ClipDraft::from)
            });
            let Some(clips) = draft else {
                if ui.button("Add sprite animation").clicked() {
                    *draft = Some(ClipDraft::default());
                }
                return None;
            };
            clips.controls(ui);
            ui.push_id(("sprite-frames", clips.active), |ui| {
                self.frames.show(
                    ui,
                    &mut clips.clips[clips.active].frames,
                    &mut clips.frame,
                    assets,
                    (texture, size),
                );
            });
            choose_clip(ui, "Starting clip", &clips.clips, &mut clips.initial);
            let definition = clips.definition(size, machine.as_deref());
            let changed = definition
                .as_ref()
                .map_or(true, |value| Some(value) != source);
            if let Err(error) = &definition
                && clips.clips.iter().any(|clip| !clip.frames.is_empty())
            {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        changed && definition.is_ok(),
                        egui::Button::new("Apply sprite animation"),
                    )
                    .clicked()
                {
                    return definition.ok().map(Some);
                }
                if ui
                    .add_enabled(changed, egui::Button::new("Revert"))
                    .clicked()
                {
                    *draft = source.map(ClipDraft::from);
                }
                if source.is_some()
                    && ui
                        .add_enabled(
                            machine.is_none(),
                            egui::Button::new("Remove sprite animation"),
                        )
                        .on_disabled_hover_text("Remove the state machine first.")
                        .clicked()
                {
                    return Some(None);
                }
                None
            })
            .inner
        })
        .flatten()?;
        Some(InspectorEdit::Apply(selection.edit(
            EntityPropertyEdit::SpriteAnimation {
                value: change.map(Box::new),
            },
        )))
    }
}

struct ClipDraft {
    clips: Vec<SpriteAnimationClip>,
    initial: usize,
    active: usize,
    frame: frames::Selection,
}

impl Default for ClipDraft {
    fn default() -> Self {
        let mut draft = Self {
            clips: Vec::new(),
            initial: 0,
            active: 0,
            frame: frames::Selection::default(),
        };
        draft.add_clip();
        draft
    }
}

impl From<&SpriteAnimation> for ClipDraft {
    fn from(source: &SpriteAnimation) -> Self {
        let initial = source
            .clips
            .iter()
            .position(|clip| clip.name == source.initial)
            .unwrap_or(0);
        Self {
            clips: source.clips.clone(),
            initial,
            active: initial,
            frame: frames::Selection::new(&source.clips[initial].frames),
        }
    }
}

impl ClipDraft {
    fn add_clip(&mut self) {
        let name = (1..)
            .map(|number| format!("Clip {number}"))
            .find(|name| !self.clips.iter().any(|clip| &clip.name == name))
            .expect("finite draft clip names");
        self.active = self.clips.len();
        self.frame.start_clip();
        self.clips.push(SpriteAnimationClip {
            name,
            fps: 8.0,
            frames: Vec::new(),
        });
    }

    fn remove_active(&mut self) {
        self.clips.remove(self.active);
        if self.initial == self.active {
            self.initial = 0;
        } else if self.initial > self.active {
            self.initial -= 1;
        }
        self.active = self.active.min(self.clips.len() - 1);
        self.frame = frames::Selection::new(&self.clips[self.active].frames);
    }

    fn definition(
        &self,
        size: [u32; 2],
        machine: Option<&AnimationStateMachine>,
    ) -> Result<SpriteAnimation> {
        let animation = SpriteAnimation {
            initial: self.clips[self.initial].name.clone(),
            clips: self.clips.clone(),
        };
        animation.validate()?;
        animation.validate_texture(size)?;
        if let Some(machine) = machine {
            for state in &machine.states {
                ensure!(
                    animation.clips.iter().any(|clip| clip.name == state.clip),
                    "State {:?} still uses clip {:?}. Assign a different clip to the state before renaming or removing this clip.",
                    state.name,
                    state.clip
                );
            }
        }
        Ok(animation)
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        if choose_clip(ui, "Editing clip", &self.clips, &mut self.active) {
            self.frame = frames::Selection::new(&self.clips[self.active].frames);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Add clip").clicked() {
                self.add_clip();
            }
            if ui
                .add_enabled(self.clips.len() > 1, egui::Button::new("Remove clip"))
                .clicked()
            {
                self.remove_active();
            }
        });
        let clip = &mut self.clips[self.active];
        ui.push_id(self.active, |ui| {
            property_row(ui, "Clip name", |ui, label| {
                ui.text_edit_singleline(&mut clip.name).labelled_by(label);
            });
            property_row(ui, "Frames per second", |ui, label| {
                ui.add(
                    egui::DragValue::new(&mut clip.fps)
                        .speed(0.1)
                        .range(f32::from_bits(1)..=f32::MAX),
                )
                .labelled_by(label);
            });
        });
    }
}

fn choose_clip(
    ui: &mut egui::Ui,
    title: &str,
    clips: &[SpriteAnimationClip],
    index: &mut usize,
) -> bool {
    let display = |clip: &SpriteAnimationClip| {
        if clip.name.trim().is_empty() {
            "Untitled clip".to_owned()
        } else {
            clip.name.clone()
        }
    };
    let old = *index;
    property_row(ui, title, |ui, label| {
        egui::ComboBox::from_id_salt("clip")
            .selected_text(display(&clips[*index]))
            .truncate()
            .show_ui(ui, |ui| {
                for (choice, clip) in clips.iter().enumerate() {
                    ui.selectable_value(index, choice, display(clip));
                }
            })
            .response
            .labelled_by(label);
    });
    old != *index
}
