use std::collections::BTreeMap;

use eframe::egui;
use zeph_render::{
    CharacterSettings, Entity, EntityScene, EntityVisual, LocomotionSettings, Project,
    editing::EditCommand,
};

use super::{Editor, scene_entities};
use crate::editor::{
    animation::clip_picker as searchable_clips, workbench_inspector::property_row,
};

const JUMP_SUGGESTIONS: &[&str] = &["Jump_Start", "Jump"];
const FALL_SUGGESTIONS: &[&str] = &["Fall_Loop", "Fall", "Jump_Loop"];

pub(super) fn rig_settings(
    scene: &EntityScene,
    project: &Project,
    actor: &str,
) -> Option<LocomotionSettings> {
    let mut visuals = scene
        .locomotion_visual_candidates(actor)
        .filter_map(|entity| {
            let choice = VisualChoice::new(entity, project)?;
            let named = |role: &str| {
                let mut matching = choice
                    .clips
                    .iter()
                    .copied()
                    .filter(|name| name.eq_ignore_ascii_case(role));
                matching
                    .next()
                    .filter(|_| matching.next().is_none())
                    .map(str::to_owned)
            };
            Some(LocomotionSettings {
                visual: entity.id.clone(),
                idle: named("Idle")?,
                walk: named("Walk")?,
                jump: JUMP_SUGGESTIONS.iter().find_map(|role| named(role)),
                fall: FALL_SUGGESTIONS.iter().find_map(|role| named(role)),
                foot_placement: None,
            })
        });
    let settings = visuals.next()?;
    visuals.next().is_none().then_some(settings)
}

struct VisualChoice<'a> {
    entity: &'a Entity,
    clips: Vec<&'a str>,
}

impl<'a> VisualChoice<'a> {
    fn new(entity: &'a Entity, project: &'a Project) -> Option<Self> {
        let Some(EntityVisual::Skinned { asset, .. }) = &entity.visual else {
            return None;
        };
        let skin = project.animation_asset(asset)?;
        let mut names = BTreeMap::new();
        for name in (0..skin.clips().len()).filter_map(|index| skin.clip_name(index)) {
            names
                .entry(name)
                .and_modify(|unique| *unique = false)
                .or_insert(true);
        }
        let clips: Vec<_> = names
            .into_iter()
            .filter_map(|(name, unique)| unique.then_some(name))
            .collect();
        (clips.len() >= 2).then_some(Self { entity, clips })
    }
}

#[derive(Clone, Default)]
struct Draft {
    visual: String,
    idle: Option<String>,
    walk: Option<String>,
    jump: Option<String>,
    fall: Option<String>,
}

impl Draft {
    fn from_settings(settings: Option<&LocomotionSettings>) -> Self {
        settings.map_or_else(Self::default, |settings| Self {
            visual: settings.visual.clone(),
            idle: Some(settings.idle.clone()),
            walk: Some(settings.walk.clone()),
            jump: settings.jump.clone(),
            fall: settings.fall.clone(),
        })
    }

    fn select(&mut self, choice: &VisualChoice<'_>) {
        self.visual.clone_from(&choice.entity.id);
        self.idle = retain_or_suggest(self.idle.as_deref(), &choice.clips, "idle", None);
        self.walk = retain_or_suggest(
            self.walk.as_deref(),
            &choice.clips,
            "walk",
            self.idle.as_deref(),
        );
        for clip in [&mut self.jump, &mut self.fall] {
            if clip
                .as_deref()
                .is_some_and(|name| !choice.clips.contains(&name))
            {
                *clip = None;
            }
        }
    }

    fn settings(
        &self,
        choice: &VisualChoice<'_>,
        current: Option<&LocomotionSettings>,
    ) -> Option<LocomotionSettings> {
        let idle = self.idle.as_deref()?;
        let walk = self.walk.as_deref()?;
        (idle != walk && choice.clips.contains(&idle) && choice.clips.contains(&walk)).then(|| {
            LocomotionSettings {
                visual: self.visual.clone(),
                idle: idle.into(),
                walk: walk.into(),
                jump: self.jump.clone(),
                fall: self.fall.clone(),
                foot_placement: current
                    .filter(|settings| settings.visual == self.visual)
                    .and_then(|settings| settings.foot_placement.clone()),
            }
        })
    }
}

impl Editor {
    pub(super) fn locomotion_draft_id(&self, actor: &str) -> egui::Id {
        egui::Id::new((
            "locomotion-draft",
            self.document.as_ref().map(|document| document.path()),
            &self.selected,
            actor,
        ))
    }

    pub(super) fn apply_character_settings(
        &mut self,
        context: &egui::Context,
        config: CharacterSettings,
    ) {
        let revision = self.session.revision();
        let draft = scene_entities(&self.session, &self.selected)
            .and_then(|scene| scene.character.as_ref())
            .and_then(|before| {
                let id = self.locomotion_draft_id(&before.actor);
                if before.actor == config.actor
                    && config.locomotion.is_none()
                    && config.root_motion.is_none()
                    && let Some(authored) = before.locomotion.as_deref()
                {
                    return Some((id, Draft::from_settings(Some(authored))));
                }
                if !only_jump_changed(before, &config) {
                    return None;
                }
                let (at, draft) = context.data(|data| data.get_temp::<(u64, Draft)>(id))?;
                (at == revision).then_some((id, draft))
            });
        self.execute(EditCommand::SetCharacter {
            scene: self.selected.clone(),
            character: Some(Box::new(config)),
        });
        let after = self.session.revision();
        if after != revision
            && let Some((id, draft)) = draft
        {
            context.data_mut(|data| data.insert_temp(id, (after, draft)));
        }
    }
}

fn only_jump_changed(before: &CharacterSettings, after: &CharacterSettings) -> bool {
    if before.motor.jump_enabled == after.motor.jump_enabled {
        return false;
    }
    let mut expected = before.clone();
    expected.motor.jump_enabled = after.motor.jump_enabled;
    &expected == after
}

pub(super) fn show(
    ui: &mut egui::Ui,
    scene: &EntityScene,
    project: &Project,
    draft_id: egui::Id,
    revision: u64,
    config: &mut CharacterSettings,
) {
    if config.root_motion.is_some() {
        ui.weak("Disable root motion in Scene Settings → Character to enable Locomotion.");
        return;
    }
    if config.locomotion.is_some() && ui.button("Disable Locomotion").clicked() {
        super::foot_placement::keep_binding(config);
        config.locomotion = None;
        return;
    }

    let choices: Vec<_> = scene
        .locomotion_visual_candidates(&config.actor)
        .filter_map(|entity| VisualChoice::new(entity, project))
        .collect();
    if choices.is_empty() {
        ui.weak("Use a skinned visual with at least two uniquely named clips.");
        return;
    }

    let current = config.locomotion.as_deref();
    let mut draft = ui
        .data(|data| data.get_temp::<(u64, Draft)>(draft_id))
        .filter(|(at, _)| *at == revision)
        .map_or_else(|| Draft::from_settings(current), |(_, draft)| draft);
    let mut selected = choices
        .iter()
        .position(|choice| choice.entity.id == draft.visual)
        .or_else(|| {
            choices
                .iter()
                .position(|choice| choice.entity.id == config.actor)
        })
        .unwrap_or(0);
    let before = selected;
    visual_picker(ui, &choices, &mut selected);
    let choice = &choices[selected];
    if draft.visual != choice.entity.id {
        draft.select(choice);
    }
    let idle_changed = clip_picker(
        ui,
        "Idle clip",
        &choice.clips,
        &mut draft.idle,
        ClipRole::Required(&mut draft.walk),
    );
    let walk_changed = clip_picker(
        ui,
        "Walk clip",
        &choice.clips,
        &mut draft.walk,
        ClipRole::Required(&mut draft.idle),
    );
    let jump_changed = config.motor.jump_enabled
        && clip_picker(
            ui,
            "Jump clip",
            &choice.clips,
            &mut draft.jump,
            ClipRole::Optional(preferred_clip(&choice.clips, JUMP_SUGGESTIONS)),
        );
    let fall_changed = clip_picker(
        ui,
        "Fall clip",
        &choice.clips,
        &mut draft.fall,
        ClipRole::Optional(preferred_clip(&choice.clips, FALL_SUGGESTIONS)),
    );
    let settings = draft.settings(choice, current);
    let commit = if let Some(current) = current {
        if settings.is_none() && draft.visual != current.visual {
            ui.weak("Choose Idle and Walk clips to switch visuals.");
            if ui.small_button("Cancel visual change").clicked() {
                draft = Draft::from_settings(Some(current));
            }
        }
        selected != before || idle_changed || walk_changed || jump_changed || fall_changed
    } else {
        ui.add_enabled(settings.is_some(), egui::Button::new("Enable Locomotion"))
            .on_hover_text("Use Idle while stopped and Walk while moving.")
            .clicked()
    };
    if commit && let Some(settings) = settings {
        if current.is_some_and(|old| old.visual != settings.visual) {
            super::foot_placement::keep_binding(config);
        }
        config.locomotion = Some(Box::new(settings));
    }
    ui.data_mut(|data| data.insert_temp(draft_id, (revision, draft)));
}

fn visual_picker(ui: &mut egui::Ui, choices: &[VisualChoice<'_>], selected: &mut usize) {
    property_row(ui, "Skinned visual", |ui, label| {
        egui::ComboBox::from_id_salt(label)
            .selected_text(&choices[*selected].entity.name)
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                for (index, choice) in choices.iter().enumerate() {
                    ui.selectable_value(selected, index, &choice.entity.name)
                        .on_hover_text(&choice.entity.id);
                }
            })
            .response
            .labelled_by(label);
    });
}

enum ClipRole<'a> {
    Required(&'a mut Option<String>),
    Optional(Option<&'a str>),
}

fn clip_picker(
    ui: &mut egui::Ui,
    title: &str,
    clips: &[&str],
    value: &mut Option<String>,
    role: ClipRole<'_>,
) -> bool {
    let (mut other, suggestion, placeholder) = match role {
        ClipRole::Required(other) => (Some(other), None, "Choose clip"),
        ClipRole::Optional(suggestion) => (None, suggestion, "None"),
    };
    let optional = other.is_none();
    let selected = value
        .as_deref()
        .map_or(placeholder, |clip| clip_caption(clip, optional));
    let assigned_elsewhere = other.as_deref().and_then(Option::as_deref);
    let ordered = suggestion.into_iter().chain(
        clips
            .iter()
            .copied()
            .filter(|&clip| Some(clip) != suggestion),
    );
    let choices = optional
        .then(|| searchable_clips::Choice::new(None, "None", value.is_none()))
        .into_iter()
        .chain(ordered.map(|clip| {
            let mut choice = searchable_clips::Choice::new(
                Some(clip),
                clip_caption(clip, optional),
                value.as_deref() == Some(clip),
            );
            choice.hover = if assigned_elsewhere == Some(clip) {
                Some("This clip is assigned to the other role. Selecting it switches the assignments.")
            } else if suggestion == Some(clip) {
                Some("Suggested clip")
            } else {
                None
            };
            choice
        }));
    let Some(picked) = searchable_clips::show(ui, title, selected, choices) else {
        return false;
    };
    if picked == value.as_deref() {
        return false;
    }
    let previous = std::mem::replace(value, picked.map(str::to_owned));
    if picked.is_some()
        && picked == assigned_elsewhere
        && let Some(other) = other.take()
    {
        *other = previous;
    }
    true
}

fn clip_caption(clip: &str, optional: bool) -> &str {
    if optional && clip == "None" {
        "None (asset clip)"
    } else {
        clip
    }
}

fn preferred_clip<'a>(clips: &[&'a str], preferred: &[&str]) -> Option<&'a str> {
    preferred.iter().find_map(|preferred| {
        clips.iter().copied().find(|name| {
            let mut words = name.split([' ', '_', '-']);
            preferred.split('_').all(|expected| {
                words
                    .next()
                    .is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
            }) && words.next().is_none()
        })
    })
}

fn retain_or_suggest(
    current: Option<&str>,
    clips: &[&str],
    suggested: &str,
    excluded: Option<&str>,
) -> Option<String> {
    current
        .filter(|name| clips.contains(name) && Some(*name) != excluded)
        .or_else(|| {
            let choices = || clips.iter().copied().filter(|&name| Some(name) != excluded);
            choices()
                .find(|name| name.eq_ignore_ascii_case(suggested))
                .or_else(|| {
                    choices().find(|name| {
                        let mut words = name.split([' ', '_', '-']);
                        words
                            .next()
                            .is_some_and(|word| word.eq_ignore_ascii_case(suggested))
                            && words
                                .next()
                                .is_some_and(|word| word.eq_ignore_ascii_case("loop"))
                            && words.next().is_none()
                    })
                })
        })
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use std::{fs, path::Path};
    use zeph_asset::{AssetId, AssetKind, encode, load_skin};

    use crate::editor::{Document, play};

    fn visual(id: &str) -> Entity {
        Entity {
            id: id.into(),
            name: id.into(),
            parent: None,
            transform: Default::default(),
            visual: None,
            components: Default::default(),
        }
    }

    #[test]
    fn clip_suggestions_prefer_idle_and_walk_loops_over_variants() {
        let clips = [
            "Idle_Talking_Loop",
            "Idle_Loop",
            "Walk_Formal_Loop",
            "Walk_Loop",
            "Walk",
        ];
        assert_eq!(
            retain_or_suggest(None, &clips, "idle", None).as_deref(),
            Some("Idle_Loop")
        );
        assert_eq!(
            retain_or_suggest(None, &clips, "walk", None).as_deref(),
            Some("Walk")
        );
        assert_eq!(
            retain_or_suggest(None, &clips, "walk", Some("Walk")).as_deref(),
            Some("Walk_Loop")
        );
        assert_eq!(
            retain_or_suggest(Some("Walk_Formal_Loop"), &clips, "walk", None).as_deref(),
            Some("Walk_Formal_Loop")
        );
    }

    #[test]
    fn airborne_suggestions_prioritize_in_place_role_names() {
        let clips = ["Jump", "Jump_Land", "Jump_Loop", "Jump-Start"];
        assert_eq!(preferred_clip(&clips, JUMP_SUGGESTIONS), Some("Jump-Start"));
        assert_eq!(preferred_clip(&clips, FALL_SUGGESTIONS), Some("Jump_Loop"));
        assert_eq!(
            preferred_clip(&["Jump_Loop", "Fall", "fall loop"], FALL_SUGGESTIONS),
            Some("fall loop")
        );
        assert_eq!(preferred_clip(&["Jump_Land"], FALL_SUGGESTIONS), None);
    }

    #[test]
    fn draft_preserves_explicit_airborne_roles_and_never_assigns_suggestions() {
        let actor = visual("actor");
        let original = VisualChoice {
            entity: &actor,
            clips: vec!["Idle", "Walk", "Jump_Start", "Jump_Loop"],
        };
        let mut draft = Draft::default();
        draft.select(&original);
        let mut settings = draft.settings(&original, None).unwrap();
        assert_eq!((&settings.jump, &settings.fall), (&None, &None));

        settings.jump = Some("Walk".into());
        settings.fall = Some("Walk".into());
        let mut draft = Draft::from_settings(Some(&settings));
        assert_eq!(
            draft.settings(&original, Some(&settings)).unwrap(),
            settings
        );

        draft.jump = Some("Jump_Start".into());
        let other = visual("other");
        let replacement = VisualChoice {
            entity: &other,
            clips: vec!["Idle", "Walk", "Jump", "Fall"],
        };
        draft.select(&replacement);
        let switched = draft.settings(&replacement, Some(&settings)).unwrap();
        assert_eq!(switched.visual, "other");
        assert_eq!(switched.jump, None);
        assert_eq!(switched.fall.as_deref(), Some("Walk"));
    }

    #[test]
    fn locomotion_clip_choices_survive_jump_and_locomotion_toggles() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let showcase = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/assets");
        let asset = AssetId::parse("anim/gltf-signal-arm")?;
        let skin = load_skin(&showcase, &asset)?;
        let roles = ["Trial Idle", "Trial Walk", "Trial Jump", "Trial Fall"];
        let clip = skin.clips()[0].clone();
        let skin = skin.with_appended_clips(roles.map(|role| (role.into(), clip.clone())))?;
        fs::create_dir_all(root.join("assets/anim"))?;
        fs::write(
            root.join("assets/anim/gltf-signal-arm.zasset"),
            encode(
                &asset,
                AssetKind::Animation,
                skin.schema_version(),
                &[],
                &skin.encode_payload(),
            )?,
        )?;
        let path = root.join("project.json");
        fs::write(
            &path,
            br#"{
            "version":1,"title":"Project","default_scene":"room",
            "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{
                "type":"entities","entities":[{"id":"actor","name":"Actor",
                    "visual":{"type":"skinned","asset":"anim/gltf-signal-arm"}}],
                "character":{"actor":"actor","colliders":[]}
            }}]
        }"#,
        )?;
        let (document, session) = Document::load(&path)?;
        let mut editor = Editor::from_session(session, root, None);
        editor.document = Some(document);
        let context = egui::Context::default();
        let key = editor.locomotion_draft_id("actor");
        let pending = Draft {
            visual: "actor".into(),
            idle: Some(roles[0].into()),
            walk: Some(roles[1].into()),
            jump: Some(roles[2].into()),
            fall: Some(roles[3].into()),
        };
        context.data_mut(|data| data.insert_temp(key, (editor.session.revision(), pending)));
        for enabled in [false, true] {
            let mut config = editor.editable_character_settings().unwrap();
            config.motor.jump_enabled = enabled;
            editor.apply_character_settings(&context, config);
            assert!(editor.error.is_none());
            let current = editor.editable_character_settings().unwrap();
            assert_eq!(current.motor.jump_enabled, enabled);
            assert!(current.locomotion.is_none());
            let (at, draft) = context
                .data(|data| data.get_temp::<(u64, Draft)>(key))
                .unwrap();
            assert_eq!(at, editor.session.revision());
            assert_eq!(draft.jump.as_deref(), Some(roles[2]));
            assert_eq!(draft.fall.as_deref(), Some(roles[3]));
        }
        let (_, draft) = context
            .data(|data| data.get_temp::<(u64, Draft)>(key))
            .unwrap();
        let authored = {
            let scene = scene_entities(&editor.session, "room").unwrap();
            let choice = VisualChoice::new(&scene.entities[0], editor.session.project()).unwrap();
            draft.settings(&choice, None).unwrap()
        };
        let mut config = editor.editable_character_settings().unwrap();
        config.locomotion = Some(Box::new(authored.clone()));
        editor.apply_character_settings(&context, config.clone());

        let mut disabled = config.clone();
        disabled.locomotion = None;
        editor.apply_character_settings(&context, disabled.clone());
        assert_eq!(editor.editable_character_settings(), Some(disabled));
        let (at, remembered) = context
            .data(|data| data.get_temp::<(u64, Draft)>(key))
            .unwrap();
        assert_eq!(at, editor.session.revision());
        let scene = scene_entities(&editor.session, "room").unwrap();
        let choice = VisualChoice::new(&scene.entities[0], editor.session.project()).unwrap();
        assert_eq!(remembered.settings(&choice, None), Some(authored.clone()));
        editor.apply_character_settings(&context, config.clone());

        config.motor.jump_enabled = false;
        editor.apply_character_settings(&context, config.clone());
        assert_eq!(editor.editable_character_settings(), Some(config.clone()));
        editor.apply_edit(EditCommand::Undo {})?;
        assert!(
            editor
                .editable_character_settings()
                .unwrap()
                .motor
                .jump_enabled
        );
        editor.apply_edit(EditCommand::Redo {})?;
        assert_eq!(editor.editable_character_settings(), Some(config));
        editor.save_project()?;

        let (_, reopened) = Document::load(&path)?;
        let mut editor = Editor::from_session(reopened, root, None);
        let config = editor.editable_character_settings().unwrap();
        assert!(!config.motor.jump_enabled);
        assert_eq!(config.locomotion.as_deref(), Some(&authored));
        editor.change_play(play::Command::Start)?;
        editor.change_play(play::Command::Stop)?;
        assert_eq!(editor.editable_character_settings(), Some(config));
        Ok(())
    }
}
