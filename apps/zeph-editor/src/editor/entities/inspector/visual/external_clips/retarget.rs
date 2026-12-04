use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_asset::{
    AssetId, CookedAssetDir, RetargetClipRecipe, RetargetJointMapping, RetargetProfile,
    RetargetTranslation, SkinAsset,
};

use super::InspectorEdit;

mod ground_contact;
#[cfg(test)]
mod profile_tests;
mod profiles;

pub(super) struct Dialog {
    root: PathBuf,
    donor: AssetId,
    target: Rig,
    load: Load,
    saved_mappings: SavedMappings,
}

enum Load {
    Pending(Receiver<Result<Donor, String>>),
    Ready(Box<Mapping>),
    Failed(String),
}

struct Donor {
    rig: Rig,
    clips: Vec<String>,
}

struct Rig {
    signature: String,
    joints: Vec<String>,
}

#[derive(Default)]
struct SavedMappings {
    names: Vec<String>,
    selected: Option<String>,
    name: String,
    feedback: Option<Result<String, String>>,
}

struct Mapping {
    donor: Donor,
    clip: usize,
    clip_filter: String,
    name: String,
    source: Vec<Option<usize>>,
    translation: Option<usize>,
    scale: f32,
    yaw: f32,
    contact: ground_contact::Draft,
}

impl Dialog {
    pub(super) fn new(ctx: egui::Context, root: &Path, donor: AssetId, target: &SkinAsset) -> Self {
        let target = Rig::new(target);
        let (send, receive) = mpsc::channel();
        let directory = root.join("assets");
        let id = donor.clone();
        let load = match std::thread::Builder::new()
            .name("retarget-donor".into())
            .spawn(move || {
                let result = load_donor(directory, id).map_err(|error| format!("{error:#}"));
                if send.send(result).is_ok() {
                    ctx.request_repaint();
                }
            }) {
            Ok(_) => Load::Pending(receive),
            Err(error) => Load::Failed(error.to_string()),
        };
        Self {
            root: root.to_owned(),
            donor,
            target,
            load,
            saved_mappings: SavedMappings::new(root),
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> (bool, Option<InspectorEdit>) {
        if let Load::Pending(receive) = &self.load {
            match receive.try_recv() {
                Ok(Ok(donor)) => {
                    self.load = Load::Ready(Box::new(Mapping::new(donor, &self.target.joints)))
                }
                Ok(Err(error)) => self.load = Load::Failed(error),
                Err(TryRecvError::Disconnected) => {
                    self.load = Load::Failed("Could not load the donor animation.".into());
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut open = true;
        let mut close = false;
        let mut applied = None;
        egui::Window::new("Retarget animation clip")
            .collapsible(false)
            .default_width(510.0)
            .vscroll(true)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.weak(self.donor.as_str());
                match &mut self.load {
                    Load::Pending(_) => {
                        ui.spinner();
                    }
                    Load::Failed(error) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    Load::Ready(_) if self.target.joints.is_empty() => {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            "The target has no unique joint names. Reimport a named skin.",
                        );
                    }
                    Load::Ready(mapping) => {
                        mapping.clip_fields(ui);
                        self.saved_mappings
                            .show(ui, &self.root, mapping, &self.target);
                        mapping.mapping_fields(ui, &self.target.joints);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    mapping.can_apply(),
                                    egui::Button::new("Retarget and add"),
                                )
                                .clicked()
                            {
                                applied = Some(InspectorEdit::RetargetClip {
                                    source: self.donor.clone(),
                                    recipe: mapping.recipe(&self.target.joints),
                                });
                                close = true;
                            }
                            close |= ui.button("Cancel").clicked();
                        });
                    }
                }
            });
        (open && !close, applied)
    }
}

impl SavedMappings {
    fn new(root: &Path) -> Self {
        let mut saved = Self::default();
        match profiles::entries(root) {
            Ok(names) => saved.names = names,
            Err(error) => {
                saved.feedback = Some(Err(format!("Could not list saved mappings: {error:#}")));
            }
        }
        saved
    }

    fn show(&mut self, ui: &mut egui::Ui, root: &Path, mapping: &mut Mapping, target: &Rig) {
        ui.group(|ui| {
            ui.strong("Saved mappings");
            ui.horizontal(|ui| {
                let label = ui.label("Saved mapping");
                ui.add_enabled_ui(!self.names.is_empty(), |ui| {
                    egui::ComboBox::from_id_salt("retarget-saved-mapping")
                        .width(180.0)
                        .truncate()
                        .selected_text(self.selected.as_deref().unwrap_or(
                            if self.names.is_empty() {
                                "No saved mappings"
                            } else {
                                "Choose mapping"
                            },
                        ))
                        .show_ui(ui, |ui| {
                            for name in &self.names {
                                if ui
                                    .selectable_label(self.selected.as_ref() == Some(name), name)
                                    .clicked()
                                {
                                    self.selected = Some(name.clone());
                                }
                            }
                        })
                        .response
                        .labelled_by(label.id);
                });
                if ui
                    .add_enabled(self.selected.is_some(), egui::Button::new("Load mapping"))
                    .clicked()
                    && let Some(name) = &self.selected
                {
                    self.feedback = Some(
                        profiles::load(root, name)
                            .and_then(|profile| mapping.load_profile(target, &profile))
                            .map(|()| format!("Loaded mapping {name}."))
                            .map_err(|error| format!("Could not load mapping {name}: {error:#}")),
                    );
                }
            });
            ui.horizontal(|ui| {
                let label = ui.label("Mapping name");
                ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(180.0))
                    .labelled_by(label.id);
                if ui
                    .add_enabled(
                        !self.name.trim().is_empty() && mapping.has_joint_mapping(),
                        egui::Button::new("Save mapping"),
                    )
                    .on_disabled_hover_text("Enter a mapping name and map at least one joint.")
                    .clicked()
                {
                    self.feedback = Some(self.save(root, &mapping.profile(target)));
                }
            });
            match &self.feedback {
                Some(Ok(message)) => {
                    ui.label(message);
                }
                Some(Err(message)) => {
                    ui.colored_label(ui.visuals().error_fg_color, message);
                }
                None => {}
            }
        });
    }

    fn save(&mut self, root: &Path, profile: &RetargetProfile) -> Result<String, String> {
        let name = self.name.trim();
        profiles::save(root, name, profile)
            .map_err(|error| format!("Could not save mapping {name}: {error:#}"))?;
        self.names = profiles::entries(root).map_err(|error| {
            format!("Saved mapping {name}, but could not list mappings: {error:#}")
        })?;
        self.selected = self
            .names
            .iter()
            .find(|entry| entry.eq_ignore_ascii_case(name))
            .cloned();
        let name = self.selected.as_deref().unwrap_or(name);
        Ok(format!("Saved mapping {name}."))
    }
}

fn load_donor(directory: PathBuf, id: AssetId) -> Result<Donor> {
    let skin = CookedAssetDir::open(&directory)?.load_skin(&id)?;
    let rig = Rig::new(&skin);
    let clips = unique_names((0..skin.clips().len()).map(|i| skin.clip_name(i)));
    ensure!(
        !rig.joints.is_empty(),
        "The donor has no unique joint names. Reimport a named skin."
    );
    ensure!(!clips.is_empty(), "The donor has no uniquely named clips.");
    Ok(Donor { rig, clips })
}

impl Rig {
    fn new(skin: &SkinAsset) -> Self {
        Self {
            signature: skin.retarget_rig_signature(),
            joints: unique_names((0..skin.joints().len()).map(|index| skin.joint_name(index))),
        }
    }

    fn joint_index(&self, name: &str, role: &str) -> Result<usize> {
        self.joints
            .iter()
            .position(|joint| joint == name)
            .with_context(|| format!("{role} joint {name:?} is missing or ambiguous"))
    }
}

fn unique_names<'a>(names: impl Iterator<Item = Option<&'a str>>) -> Vec<String> {
    let names: Vec<_> = names
        .flatten()
        .filter(|name| !name.trim().is_empty())
        .collect();
    let mut seen = HashSet::new();
    let duplicates: HashSet<_> = names
        .iter()
        .copied()
        .filter(|name| !seen.insert(*name))
        .collect();
    names
        .into_iter()
        .filter(|name| !duplicates.contains(name))
        .map(str::to_owned)
        .collect()
}

impl Mapping {
    fn new(donor: Donor, target: &[String]) -> Self {
        let source = suggest(&donor.rig.joints, target);
        let name = output_name(&donor.clips[0]);
        Self {
            donor,
            clip: 0,
            clip_filter: String::new(),
            name,
            source,
            translation: None,
            scale: 1.0,
            yaw: 0.0,
            contact: ground_contact::Draft::new(target),
        }
    }

    fn clip_fields(&mut self, ui: &mut egui::Ui) {
        let previous = self.clip;
        ui.horizontal(|ui| {
            let label = ui.label("Donor clip");
            egui::ComboBox::from_id_salt("donor-clip")
                .selected_text(&self.donor.clips[self.clip])
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show_ui(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.clip_filter).hint_text("Find clip"),
                    );
                    let filter = self.clip_filter.trim().to_ascii_lowercase();
                    for (index, name) in self.donor.clips.iter().enumerate() {
                        if (filter.is_empty() || name.to_ascii_lowercase().contains(&filter))
                            && ui.selectable_value(&mut self.clip, index, name).clicked()
                        {
                            ui.close();
                        }
                    }
                })
                .response
                .labelled_by(label.id);
        });
        if self.clip != previous {
            if self.name == output_name(&self.donor.clips[previous]) {
                self.name = output_name(&self.donor.clips[self.clip]);
            }
            self.contact.reset_clip();
        }
        ui.horizontal(|ui| {
            let label = ui.label("New clip name");
            ui.text_edit_singleline(&mut self.name)
                .labelled_by(label.id);
        });
    }

    fn mapping_fields(&mut self, ui: &mut egui::Ui, target: &[String]) {
        let mapped = self.source.iter().flatten().count();
        ui.horizontal(|ui| {
            ui.label(format!("Joint mapping ({mapped} matched)"));
            if ui.button("Match names").clicked() {
                self.source = suggest(&self.donor.rig.joints, target);
                self.translation = self
                    .translation
                    .filter(|&index| self.source[index].is_some());
            }
        });
        egui::ScrollArea::vertical()
            .max_height(280.0)
            .show(ui, |ui| {
                egui::Grid::new("retarget-joint-mapping")
                    .striped(true)
                    .show(ui, |ui| {
                        ui.strong("Target joint");
                        ui.strong("Donor joint");
                        ui.end_row();
                        for (index, (name, source)) in
                            target.iter().zip(&mut self.source).enumerate()
                        {
                            let label = ui.label(name);
                            let selected = source
                                .map_or("Keep rest pose", |slot| &self.donor.rig.joints[slot]);
                            egui::ComboBox::from_id_salt(("retarget-joint", index))
                                .selected_text(selected)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(source, None, "Keep rest pose");
                                    for (index, joint) in self.donor.rig.joints.iter().enumerate() {
                                        ui.selectable_value(source, Some(index), joint);
                                    }
                                })
                                .response
                                .labelled_by(label.id);
                            ui.end_row();
                        }
                    });
            });
        if self
            .translation
            .is_some_and(|index| self.source[index].is_none())
        {
            self.translation = None;
        }
        ui.collapsing("Translation and facing", |ui| {
            egui::ComboBox::from_id_salt("retarget-translation")
                .selected_text(
                    self.translation
                        .map_or("Keep target positions", |index| &target[index]),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.translation, None, "Keep target positions");
                    for (index, name) in target
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| self.source[*index].is_some())
                    {
                        ui.selectable_value(&mut self.translation, Some(index), name);
                    }
                })
                .response
                .on_hover_text(
                    "Transfer one mapped joint's displacement, such as hip bounce or root travel.",
                );
            if self.translation.is_some() {
                ui.horizontal(|ui| {
                    let label = ui.label("Travel scale");
                    ui.add(
                        egui::DragValue::new(&mut self.scale)
                            .range(0.001..=100.0)
                            .clamp_existing_to_range(false)
                            .speed(0.01),
                    )
                    .labelled_by(label.id);
                });
            }
            ui.horizontal(|ui| {
                let label = ui.label("Donor facing adjustment");
                ui.add(
                    egui::DragValue::new(&mut self.yaw)
                        .range(-180.0..=180.0)
                        .clamp_existing_to_range(false)
                        .suffix("°"),
                )
                .labelled_by(label.id);
            });
        });
        self.contact.show(ui, target);
        if !self.unique_sources() {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "Assign each donor joint to one target joint.",
            );
        }
    }

    fn unique_sources(&self) -> bool {
        let mut seen = HashSet::new();
        self.source.iter().flatten().all(|index| seen.insert(index))
    }

    fn has_joint_mapping(&self) -> bool {
        self.source.iter().any(Option::is_some) && self.unique_sources()
    }

    fn can_apply(&self) -> bool {
        self.has_joint_mapping()
            && self.contact.can_apply()
            && !self.name.trim().is_empty()
            && self.name.trim().len() <= 255
    }

    fn joint_mappings(&self, target: &[String]) -> Vec<RetargetJointMapping> {
        self.source
            .iter()
            .copied()
            .zip(target)
            .filter_map(|(source, target)| {
                Some(RetargetJointMapping {
                    source: self.donor.rig.joints[source?].clone(),
                    target: target.clone(),
                })
            })
            .collect()
    }

    fn translation_settings(&self, target: &[String]) -> Option<RetargetTranslation> {
        let index = self.translation?;
        Some(RetargetTranslation {
            source: self.donor.rig.joints[self.source[index]?].clone(),
            target: target[index].clone(),
            scale: self.scale,
        })
    }

    fn recipe(&self, target: &[String]) -> RetargetClipRecipe {
        RetargetClipRecipe {
            source_clip: self.donor.clips[self.clip].clone(),
            name: self.name.trim().to_owned(),
            joints: self.joint_mappings(target),
            translation: self.translation_settings(target),
            alignment_yaw_degrees: self.yaw,
            ground_contact: self.contact.settings(target),
        }
    }

    fn profile(&self, target: &Rig) -> RetargetProfile {
        RetargetProfile {
            version: RetargetProfile::VERSION,
            donor_rig: self.donor.rig.signature.clone(),
            target_rig: target.signature.clone(),
            joints: self.joint_mappings(&target.joints),
            translation: self.translation_settings(&target.joints),
            alignment_yaw_degrees: self.yaw,
        }
    }

    fn load_profile(&mut self, target: &Rig, profile: &RetargetProfile) -> Result<()> {
        profile.validate()?;
        ensure!(
            profile.donor_rig == self.donor.rig.signature,
            "The saved mapping uses a different donor rig"
        );
        ensure!(
            profile.target_rig == target.signature,
            "The saved mapping uses a different target rig"
        );
        let mut source = vec![None; target.joints.len()];
        for mapping in &profile.joints {
            let donor_index = self.donor.rig.joint_index(&mapping.source, "Donor")?;
            let target_index = target.joint_index(&mapping.target, "Target")?;
            source[target_index] = Some(donor_index);
        }
        let (translation, scale) = match &profile.translation {
            // Validation guarantees this exact joint pair was resolved above.
            Some(settings) => (
                Some(target.joint_index(&settings.target, "Target")?),
                settings.scale,
            ),
            None => (None, 1.0),
        };
        self.source = source;
        self.translation = translation;
        self.scale = scale;
        self.yaw = profile.alignment_yaw_degrees;
        Ok(())
    }
}

fn output_name(name: &str) -> String {
    format!("{name} (retargeted)")
}

fn suggest(source: &[String], target: &[String]) -> Vec<Option<usize>> {
    let mut by_joint = HashMap::new();
    for (index, name) in source.iter().enumerate() {
        by_joint
            .entry(joint_key(name))
            .and_modify(|slot| *slot = None)
            .or_insert(Some(index));
    }
    let mut matches: Vec<_> = target
        .iter()
        .map(|name| by_joint.get(&joint_key(name)).copied().flatten())
        .collect();
    let mut source_counts = vec![0; source.len()];
    for &source in matches.iter().flatten() {
        source_counts[source] += 1;
    }
    for source in &mut matches {
        *source = source.filter(|&index| source_counts[index] == 1);
    }
    matches
}

fn joint_key(name: &str) -> String {
    let short_name = name.rsplit(':').next().unwrap_or(name);
    let folded = short_name.to_ascii_lowercase();
    let (side, joint) = if let Some(joint) = folded.strip_prefix("left") {
        ("l", joint)
    } else if let Some(joint) = folded.strip_prefix("right") {
        ("r", joint)
    } else if let Some((joint, side @ ("l" | "r"))) = folded.rsplit_once(['.', '_', '-']) {
        (side, joint)
    } else {
        ("", folded.as_str())
    };
    let normalized: String = joint.chars().filter(char::is_ascii_alphanumeric).collect();
    let canonical = match (side, normalized.as_str()) {
        ("", "pelvis") => "hips",
        ("l" | "r", "thigh" | "upleg") => "upperleg",
        ("l" | "r", "calf" | "shin" | "leg") => "lowerleg",
        ("l" | "r", "ball" | "toe" | "toebase") => "toes",
        ("l" | "r", "arm") => "upperarm",
        ("l" | "r", "forearm") => "lowerarm",
        _ => &normalized,
    };
    format!("{side}:{canonical}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retarget_suggestions_match_common_names_and_leave_conflicts_unassigned() {
        let source =
            ["pelvis", "thigh_l", "calf_l", "foot_l", "ball_l", "foot_r"].map(str::to_owned);
        let target = [
            "hips",
            "upperleg.l",
            "mixamorig:LeftLeg",
            "foot.l",
            "toes.l",
            "foot.r",
            "RightFoot",
            "head",
        ]
        .map(str::to_owned);
        assert_eq!(
            suggest(&source, &target),
            [
                Some(0),
                Some(1),
                Some(2),
                Some(3),
                Some(4),
                None,
                None,
                None
            ]
        );
    }
}
