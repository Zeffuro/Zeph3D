use anyhow::{Result, ensure};
use eframe::egui;
use zeph_render::{
    AmbientOcclusionSettings, BloomSettings, FogSettings, GradeSettings, HeightFogSettings,
    LightingView, LocalLight, Scene, SceneEffects, ScreenEdgeSettings, ShadowCascadeSettings,
    editing::{EditCommand, EditSession},
};

use super::{Editor, PreviewRestart};

mod hdr;
mod local_lights;
mod screen_edges;
mod transparency;
pub(super) use hdr::SET_ENTITY_HDR;
pub(super) use local_lights::{default_local_light, default_spot_cone};
pub(super) use transparency::{
    SET_ALPHA_TO_COVERAGE, SET_VISIBILITY_TRANSPARENCY, transparency_label,
};

pub(super) const SET_LOCAL_LIGHTS: &str = "set_local_lights";
pub(super) const SET_SHADOW_CASCADES: &str = "set_shadow_cascades";
pub(super) const SET_FOG: &str = "set_fog";
pub(super) const SET_HEIGHT_FOG: &str = "set_height_fog";
pub(super) const SET_BLOOM: &str = "set_bloom";
pub(super) const SET_SCREEN_EDGES: &str = "set_screen_edges";
pub(super) const SET_GRADE: &str = "set_grade";
pub(super) const SET_AO: &str = "set_ambient_occlusion";

pub(super) struct Draft<T>(Option<(String, u64, T)>);

impl<T> Default for Draft<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Draft<T> {
    pub(super) fn for_scene(&self, scene: &str) -> Option<&T> {
        self.0
            .as_ref()
            .filter(|(id, _, _)| id == scene)
            .map(|(_, _, draft)| draft)
    }

    pub(super) fn carry_revision(&mut self, previous: u64, revision: u64) {
        if let Some((_, at, _)) = &mut self.0
            && *at == previous
        {
            *at = revision;
        }
    }

    pub(super) fn value(
        &mut self,
        scene: &str,
        revision: u64,
        initial: impl FnOnce() -> T,
    ) -> &mut T {
        if self
            .0
            .as_ref()
            .is_none_or(|(id, at, _)| id != scene || *at != revision)
        {
            self.0 = Some((scene.to_owned(), revision, initial()));
        }
        &mut self.0.as_mut().expect("settings draft initialized").2
    }

    fn at_revision(&self, scene: &str, revision: u64) -> Option<&T> {
        self.0
            .as_ref()
            .filter(|(id, at, _)| id == scene && *at == revision)
            .map(|(_, _, value)| value)
    }
}

impl Editor {
    pub(super) fn local_lights(&self) -> Option<&[LocalLight]> {
        scene(&self.session, &self.selected)?.local_lights()
    }

    pub(super) fn shadow_cascades(&self) -> Option<ShadowCascadeSettings> {
        scene(&self.session, &self.selected)?.shadow_cascades()
    }

    pub(super) fn fog(&self) -> Option<FogSettings> {
        scene(&self.session, &self.selected)?.fog()
    }

    pub(super) fn height_fog(&self) -> Option<HeightFogSettings> {
        scene(&self.session, &self.selected)?.height_fog()
    }

    pub(super) fn bloom(&self) -> Option<BloomSettings> {
        scene(&self.session, &self.selected)?.bloom()
    }

    pub(super) fn screen_edges(&self) -> Option<ScreenEdgeSettings> {
        scene(&self.session, &self.selected)?.screen_edges()
    }

    pub(super) fn grade(&self) -> Option<GradeSettings> {
        scene(&self.session, &self.selected)?.grade()
    }

    pub(super) fn ambient_occlusion(&self) -> Option<AmbientOcclusionSettings> {
        scene(&self.session, &self.selected)?.ambient_occlusion()
    }

    pub(super) fn viewport_scene_effects(&self) -> Option<(SceneEffects, SceneEffects)> {
        let authored = SceneEffects::from_scene(scene(&self.session, &self.selected)?)?;
        let id = &self.selected;
        let revision = self.session.revision();
        let draft = SceneEffects {
            fog: self
                .fog_draft
                .at_revision(id, revision)
                .copied()
                .unwrap_or(authored.fog),
            height_fog: self
                .height_fog_draft
                .at_revision(id, revision)
                .copied()
                .unwrap_or(authored.height_fog),
            bloom: self
                .bloom_draft
                .at_revision(id, revision)
                .copied()
                .unwrap_or(authored.bloom),
            screen_edges: self
                .screen_edge_draft
                .at_revision(id, revision)
                .copied()
                .map(Some)
                .unwrap_or(authored.screen_edges),
            grade: self
                .grade_draft
                .at_revision(id, revision)
                .copied()
                .unwrap_or(authored.grade),
            ambient_occlusion: self
                .ao_draft
                .at_revision(id, revision)
                .copied()
                .unwrap_or(authored.ambient_occlusion),
        };
        Some((authored, draft))
    }

    pub(super) fn set_lighting_preview(&mut self, view: LightingView, enabled: bool) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            self.local_lights().is_some(),
            "Open a scene with HDR lighting"
        );
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        if enabled && self.lighting_preview != Some(view) {
            self.lighting_preview = Some(view);
            self.preview_pending = true;
        } else if !enabled && self.lighting_preview == Some(view) {
            self.lighting_preview = None;
            self.restart_preview
                .get_or_insert(PreviewRestart::PreserveTick);
            self.preview_pending = true;
        }
        Ok(())
    }

    pub(super) fn shadow_cascade_settings(&mut self, ui: &mut egui::Ui) {
        if self.local_lights().is_none() {
            return;
        }
        let current = self.shadow_cascades();
        let draft =
            self.shadow_cascade_draft
                .value(&self.selected, self.session.revision(), || current);
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut preview = None;
        let mut apply = None;
        egui::CollapsingHeader::new("Directional shadows")
            .default_open(current.is_some())
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    for (label, view) in [
                        ("Preview cascade zones", LightingView::ShadowCascades),
                        ("Preview shadow depth", LightingView::Shadow),
                    ] {
                        let mut enabled = self.lighting_preview == Some(view);
                        if ui.checkbox(&mut enabled, label).changed() {
                            preview = Some((view, enabled));
                        }
                    }
                    if let Some(shadows) = draft {
                        ui.checkbox(&mut shadows.enabled, "Use cascades")
                            .on_hover_text("Disable to use a single shadow map.");
                        number(
                            ui,
                            "Split depth",
                            &mut shadows.split_depth,
                            0.2..=128.0,
                            0.1,
                        );
                        number(
                            ui,
                            "Blend width",
                            &mut shadows.blend_width,
                            0.25..=32.0,
                            0.05,
                        );
                        number(ui, "Far depth", &mut shadows.far_depth, 0.2..=128.0, 0.1);
                        if ui.small_button("Remove cascade settings").clicked() {
                            *draft = None;
                        }
                    } else if ui.button("Add cascade settings").clicked() {
                        *draft = Some(ShadowCascadeSettings::default());
                    }
                    ui.horizontal_wrapped(|ui| {
                        let changed = *draft != current;
                        if ui
                            .add_enabled(changed, egui::Button::new("Apply shadow settings"))
                            .clicked()
                        {
                            apply = Some(*draft);
                        }
                        if ui
                            .add_enabled(changed, egui::Button::new("Revert changes"))
                            .clicked()
                        {
                            *draft = current;
                        }
                    });
                });
            });
        if let Some((view, enabled)) = preview
            && let Err(error) = self.set_lighting_preview(view, enabled)
        {
            self.error = Some(format!("{error:#}"));
        }
        if let Some(shadow_cascades) = apply {
            self.execute(EditCommand::SetShadowCascades {
                scene: self.selected.clone(),
                shadow_cascades,
            });
        }
    }

    pub(super) fn fog_settings(&mut self, ui: &mut egui::Ui) {
        if self.local_lights().is_none() {
            return;
        }
        let current = self.fog();
        let revision = self.session.revision();
        let draft = self.fog_draft.value(&self.selected, revision, || current);
        let previous = *draft;
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let current_preview = self.lighting_preview == Some(LightingView::Fog);
        let mut preview = current_preview;
        let mut apply = None;
        egui::CollapsingHeader::new("Fog")
            .default_open(current.is_some())
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    ui.checkbox(&mut preview, "Preview fog factor");
                    if let Some(fog) = draft {
                        ui.checkbox(&mut fog.enabled, "Enabled");
                        edit_color(ui, &mut fog.color);
                        number(ui, "Near distance", &mut fog.near, 0.0..=10_000.0, 0.05);
                        number(ui, "Far distance", &mut fog.far, 0.0..=10_000.0, 0.05);
                        number(ui, "Strength", &mut fog.strength, 0.0..=1.0, 0.01);
                        if ui.small_button("Remove fog").clicked() {
                            *draft = None;
                        }
                    } else if ui.button("Add fog").clicked() {
                        *draft = Some(FogSettings {
                            enabled: true,
                            color: [0.20, 0.32, 0.46],
                            near: 6.0,
                            far: 10.0,
                            strength: 0.8,
                        });
                    }
                    ui.horizontal_wrapped(|ui| {
                        let changed = *draft != current;
                        if ui
                            .add_enabled(changed, egui::Button::new("Apply fog"))
                            .clicked()
                        {
                            apply = Some(*draft);
                        }
                        if ui
                            .add_enabled(changed, egui::Button::new("Revert changes"))
                            .clicked()
                        {
                            *draft = current;
                        }
                    });
                });
            });
        self.preview_pending |= *draft != previous;
        if preview != current_preview
            && let Err(error) = self.set_lighting_preview(LightingView::Fog, preview)
        {
            self.error = Some(format!("{error:#}"));
        }
        if let Some(fog) = apply {
            self.execute(EditCommand::SetFog {
                scene: self.selected.clone(),
                fog,
            });
        }
    }

    pub(super) fn height_fog_settings(&mut self, ui: &mut egui::Ui) {
        if self.local_lights().is_none() {
            return;
        }
        let current = self.height_fog();
        let draft = self
            .height_fog_draft
            .value(&self.selected, self.session.revision(), || current);
        let previous = *draft;
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let current_preview = self.lighting_preview == Some(LightingView::Fog);
        let mut preview = current_preview;
        let mut apply = None;
        egui::CollapsingHeader::new("Height fog")
            .default_open(current.is_some())
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    ui.checkbox(&mut preview, "Preview combined fog factor");
                    if let Some(fog) = draft {
                        ui.checkbox(&mut fog.enabled, "Enabled");
                        edit_color(ui, &mut fog.color);
                        number(
                            ui,
                            "Base height",
                            &mut fog.base_height,
                            -10_000.0..=10_000.0,
                            0.05,
                        );
                        number(
                            ui,
                            "Half height",
                            &mut fog.half_height,
                            0.05..=10_000.0,
                            0.05,
                        );
                        number(ui, "Density", &mut fog.density, 0.0..=4.0, 0.01);
                        if ui.small_button("Remove height fog").clicked() {
                            *draft = None;
                        }
                    } else if ui.button("Add height fog").clicked() {
                        *draft = Some(HeightFogSettings::default());
                    }
                    ui.horizontal_wrapped(|ui| {
                        let changed = *draft != current;
                        if ui
                            .add_enabled(changed, egui::Button::new("Apply height fog"))
                            .clicked()
                        {
                            apply = Some(*draft);
                        }
                        if ui
                            .add_enabled(changed, egui::Button::new("Revert changes"))
                            .clicked()
                        {
                            *draft = current;
                        }
                    });
                });
            });
        self.preview_pending |= *draft != previous;
        if preview != current_preview
            && let Err(error) = self.set_lighting_preview(LightingView::Fog, preview)
        {
            self.error = Some(format!("{error:#}"));
        }
        if let Some(height_fog) = apply {
            self.execute(EditCommand::SetHeightFog {
                scene: self.selected.clone(),
                height_fog,
            });
        }
    }

    pub(super) fn bloom_settings(&mut self, ui: &mut egui::Ui) {
        if self.local_lights().is_none() {
            return;
        }
        let current = self.bloom();
        let revision = self.session.revision();
        let draft = self.bloom_draft.value(&self.selected, revision, || current);
        let previous = *draft;
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let current_preview = self.lighting_preview == Some(LightingView::Bloom);
        let mut preview = current_preview;
        let mut apply = None;
        egui::CollapsingHeader::new("Bloom")
            .default_open(current.is_some())
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    ui.checkbox(&mut preview, "Preview bloom only");
                    if let Some(bloom) = draft {
                        ui.checkbox(&mut bloom.enabled, "Enabled");
                        number(ui, "Threshold", &mut bloom.threshold, 0.0..=100.0, 0.05);
                        number(ui, "Intensity", &mut bloom.intensity, 0.0..=4.0, 0.02);
                        if ui.small_button("Remove bloom").clicked() {
                            *draft = None;
                        }
                    } else if ui.button("Add bloom").clicked() {
                        *draft = Some(BloomSettings {
                            enabled: true,
                            threshold: 1.0,
                            intensity: 0.65,
                        });
                    }
                    ui.horizontal_wrapped(|ui| {
                        let changed = *draft != current;
                        if ui
                            .add_enabled(changed, egui::Button::new("Apply bloom"))
                            .clicked()
                        {
                            apply = Some(*draft);
                        }
                        if ui
                            .add_enabled(changed, egui::Button::new("Revert changes"))
                            .clicked()
                        {
                            *draft = current;
                        }
                    });
                });
            });
        self.preview_pending |= *draft != previous;
        if preview != current_preview
            && let Err(error) = self.set_lighting_preview(LightingView::Bloom, preview)
        {
            self.error = Some(format!("{error:#}"));
        }
        if let Some(bloom) = apply {
            self.execute(EditCommand::SetBloom {
                scene: self.selected.clone(),
                bloom,
            });
        }
    }

    pub(super) fn grade_settings(&mut self, ui: &mut egui::Ui) {
        if self.local_lights().is_none() {
            return;
        }
        let current = self.grade();
        let revision = self.session.revision();
        let draft = self.grade_draft.value(&self.selected, revision, || current);
        let previous = *draft;
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let current_preview = self.lighting_preview == Some(LightingView::Ungraded);
        let mut preview = current_preview;
        let mut apply = None;
        egui::CollapsingHeader::new("Color grade")
            .default_open(current.is_some())
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    ui.checkbox(&mut preview, "Preview ungraded");
                    if let Some(grade) = draft {
                        ui.checkbox(&mut grade.enabled, "Enabled");
                        number(ui, "Contrast", &mut grade.contrast, 0.0..=2.0, 0.01);
                        number(ui, "Saturation", &mut grade.saturation, 0.0..=2.0, 0.01);
                        number(ui, "Warmth", &mut grade.balance.warmth, -1.0..=1.0, 0.01);
                        number(ui, "Tint", &mut grade.balance.tint, -1.0..=1.0, 0.01);
                        ui.collapsing("Tonal ranges", |ui| {
                            for (label, color) in [
                                ("Shadows", &mut grade.balance.shadows),
                                ("Midtones", &mut grade.balance.midtones),
                                ("Highlights", &mut grade.balance.highlights),
                            ] {
                                ui.push_id(label, |ui| {
                                    ui.horizontal(|ui| {
                                        effect_label(ui, label);
                                        if let Some(value) = super::color::pick(ui, *color) {
                                            *color = value;
                                        }
                                    })
                                });
                            }
                            let gap = zeph_render::ColorBalance::MIN_LEVEL_RANGE;
                            number(
                                ui,
                                "Black point",
                                &mut grade.balance.black_point,
                                0.0..=grade.balance.white_point - gap,
                                0.005,
                            );
                            number(
                                ui,
                                "White point",
                                &mut grade.balance.white_point,
                                grade.balance.black_point + gap..=1.0,
                                0.005,
                            );
                        });
                        for (label, gain) in ["Red gain", "Green gain", "Blue gain"]
                            .into_iter()
                            .zip(&mut grade.gain)
                        {
                            number(ui, label, gain, 0.0..=2.0, 0.01);
                        }
                        if ui.small_button("Remove color grade").clicked() {
                            *draft = None;
                        }
                    } else if ui.button("Add color grade").clicked() {
                        *draft = Some(GradeSettings::default());
                    }
                    ui.horizontal_wrapped(|ui| {
                        let changed = *draft != current;
                        if ui
                            .add_enabled(changed, egui::Button::new("Apply grade"))
                            .clicked()
                        {
                            apply = Some(*draft);
                        }
                        if ui
                            .add_enabled(changed, egui::Button::new("Revert changes"))
                            .clicked()
                        {
                            *draft = current;
                        }
                    });
                });
            });
        self.preview_pending |= *draft != previous;
        if preview != current_preview
            && let Err(error) = self.set_lighting_preview(LightingView::Ungraded, preview)
        {
            self.error = Some(format!("{error:#}"));
        }
        if let Some(grade) = apply {
            self.execute(EditCommand::SetGrade {
                scene: self.selected.clone(),
                grade,
            });
        }
    }

    pub(super) fn ao_settings(&mut self, ui: &mut egui::Ui) {
        if self.local_lights().is_none() {
            return;
        }
        let current = self.ambient_occlusion();
        let draft = self
            .ao_draft
            .value(&self.selected, self.session.revision(), || current);
        let previous = *draft;
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut preview = None;
        let mut apply = None;
        egui::CollapsingHeader::new("Ambient occlusion")
            .default_open(current.is_some())
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    for (label, view) in [
                        ("Preview AO factor", LightingView::AmbientOcclusion),
                        ("Preview linear depth", LightingView::LinearDepth),
                    ] {
                        let before = self.lighting_preview == Some(view);
                        let mut enabled = before;
                        if ui.checkbox(&mut enabled, label).changed() {
                            preview = Some((view, enabled));
                        }
                    }
                    if let Some(ao) = draft {
                        ui.checkbox(&mut ao.enabled, "Enabled");
                        number(ui, "Radius", &mut ao.radius, 0.1..=4.0, 0.01);
                        number(ui, "Intensity", &mut ao.intensity, 0.0..=4.0, 0.01);
                        ui.checkbox(&mut ao.multi_bounce, "Multi-bounce")
                            .on_hover_text("Recover some diffuse ambient light near occluded surfaces using their base color.");
                        if ui.small_button("Remove ambient occlusion").clicked() {
                            *draft = None;
                        }
                    } else if ui.button("Add ambient occlusion").clicked() {
                        *draft = Some(AmbientOcclusionSettings::default());
                    }
                    ui.horizontal_wrapped(|ui| {
                        let changed = *draft != current;
                        if ui
                            .add_enabled(changed, egui::Button::new("Apply AO"))
                            .clicked()
                        {
                            apply = Some(*draft);
                        }
                        if ui
                            .add_enabled(changed, egui::Button::new("Revert changes"))
                            .clicked()
                        {
                            *draft = current;
                        }
                    });
                });
            });
        self.preview_pending |= *draft != previous;
        if let Some((view, enabled)) = preview
            && let Err(error) = self.set_lighting_preview(view, enabled)
        {
            self.error = Some(format!("{error:#}"));
        }
        if let Some(ambient_occlusion) = apply {
            self.execute(EditCommand::SetAmbientOcclusion {
                scene: self.selected.clone(),
                ambient_occlusion,
            });
        }
    }
}

pub(super) fn scene<'a>(session: &'a EditSession, id: &str) -> Option<&'a Scene> {
    let project = session.project();
    project.scenes.get(project.scene_index(Some(id)).ok()?)
}

fn edit_color(ui: &mut egui::Ui, color: &mut [f32; 3]) {
    ui.horizontal(|ui| {
        let label = effect_label(ui, "Color");
        if let Some(candidate) = ui
            .push_id(label.id, |ui| super::color::pick(ui, *color))
            .inner
        {
            *color = candidate;
        }
    });
}

fn number(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    bounds: std::ops::RangeInclusive<f32>,
    speed: f32,
) {
    ui.horizontal(|ui| {
        let label = effect_label(ui, label);
        ui.add(
            egui::DragValue::new(value)
                .speed(speed)
                .range(bounds)
                .clamp_existing_to_range(false),
        )
        .labelled_by(label.id);
    });
}

fn effect_label(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let width = (ui.available_width() * 0.53).min(118.0);
    ui.add_sized(
        [width, ui.spacing().interact_size.y],
        egui::Label::new(label).truncate(),
    )
    .on_hover_text(label)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::editor::actions::{REDO, UNDO};

    #[test]
    fn grade_draft_is_previewed_only_for_its_revision() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "hdr":{"grade":{"saturation":0.8}},
                "geometry":{"type":"entities","entities":[{"id":"cube","name":"Cube","visual":{"type":"cube"}}]}}]
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            Path::new("."),
            None,
        );
        let original = editor.session.manifest_json()?;
        let (authored, _) = editor.viewport_scene_effects().unwrap();
        let grade = GradeSettings {
            saturation: 0.25,
            ..authored.grade.unwrap()
        };
        *editor
            .grade_draft
            .value(&editor.selected, editor.session.revision(), || {
                authored.grade
            }) = Some(grade);
        assert_eq!(
            editor.viewport_scene_effects().unwrap().1.grade,
            Some(grade)
        );
        assert_eq!(editor.session.manifest_json()?, original);

        editor.apply_edit(EditCommand::SetProjectTitle {
            title: "Revised".into(),
        })?;
        assert_eq!(editor.viewport_scene_effects(), Some((authored, authored)));
        Ok(())
    }

    #[test]
    fn idle_fog_inspector_preserves_authored_color() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Project","default_scene":"fog",
            "scenes":[{
                "id":"fog","title":"Fog","background":[0,0,0],
                "geometry":{
                    "type":"hdr_lighting","asset":"mesh/beacon","exposure_ev":0,"sun_intensity":1,
                    "fog":{"color":[0.20,0.32,0.46],"near":6.1,"far":10.2,"strength":0.84}
                }
            }]
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            Path::new("."),
            None,
        );
        let authored = editor.fog().expect("authored fog");
        let context = egui::Context::default();
        let _ = context.run_ui(Default::default(), |ui| editor.fog_settings(ui));
        let draft = editor.fog_draft.0.unwrap().2.unwrap();
        assert_eq!(
            draft.color.map(f32::to_bits),
            authored.color.map(f32::to_bits)
        );
        assert_eq!(draft, authored);
        assert!(!editor.session.is_dirty());
        Ok(())
    }

    #[test]
    fn height_fog_action_preserves_preview_and_history_on_failure() -> Result<()> {
        let manifest = br#"{
            "version":1,"title":"Project","default_scene":"fog",
            "scenes":[{
                "id":"fog","title":"Fog","background":[0,0,0],
                "geometry":{"type":"hdr_lighting","asset":"mesh/beacon","exposure_ev":0,"sun_intensity":1}
            }]
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            Path::new("."),
            None,
        );
        editor.set_lighting_preview(LightingView::Fog, true)?;
        let command = |height_fog| {
            Some(EditCommand::SetHeightFog {
                scene: "fog".into(),
                height_fog: Some(height_fog),
            })
        };
        let valid = HeightFogSettings::default();
        editor.restart_preview = None;
        editor.preview_pending = false;
        assert!(
            editor
                .invoke_action(
                    SET_HEIGHT_FOG,
                    command(HeightFogSettings {
                        half_height: 0.0,
                        ..valid
                    })
                )
                .is_err()
        );
        assert!(editor.height_fog().is_none());
        assert!(!editor.session.can_undo());
        assert!(editor.restart_preview.is_none());
        assert!(!editor.preview_pending);

        editor.invoke_action(SET_HEIGHT_FOG, command(valid))?;
        assert_eq!(editor.height_fog(), Some(valid));
        assert!(matches!(
            editor.restart_preview.take(),
            Some(PreviewRestart::PreserveTick)
        ));
        editor.invoke_action(UNDO, None)?;
        assert!(editor.height_fog().is_none());
        assert!(matches!(
            editor.restart_preview.take(),
            Some(PreviewRestart::PreserveTick)
        ));
        editor.invoke_action(REDO, None)?;
        assert_eq!(editor.height_fog(), Some(valid));
        assert!(matches!(
            editor.restart_preview.take(),
            Some(PreviewRestart::PreserveTick)
        ));
        assert_eq!(editor.lighting_preview, Some(LightingView::Fog));
        Ok(())
    }
}
