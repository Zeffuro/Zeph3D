use eframe::egui;
use zeph_render::{LightingView, Scene, ShadowCascadeSettings, ShadowFilter, editing::EditCommand};

use super::{Editor, LightingDraft, number, scene};

impl Editor {
    pub(in crate::editor) fn shadow_cascade_settings(&mut self, ui: &mut egui::Ui) {
        if self.local_lights().is_none() {
            return;
        }
        let current = self.shadow_cascades();
        let authored = scene(&self.session, &self.selected).and_then(Scene::hdr);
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
                    let revision = self.session.revision();
                    if let Some(authored) = authored {
                        let study = self
                            .hdr_draft
                            .value(&self.selected, revision, || LightingDraft::new(authored));
                        let before = study.preview();
                        ui.add_enabled_ui(!study.original, |ui| {
                            cascade_controls(ui, &mut study.settings.shadow_cascades)
                        });
                        if study.actions(ui, authored) {
                            apply = Some(EditCommand::SetEntityHdr {
                                scene: self.selected.clone(),
                                hdr: Some(Box::new(study.settings.clone())),
                            });
                        }
                        if study.preview() != before {
                            self.preview_pending = true;
                            ui.ctx().request_repaint();
                        }
                    } else {
                        let draft =
                            self.shadow_cascade_draft
                                .value(&self.selected, revision, || current);
                        cascade_controls(ui, draft);
                        ui.horizontal_wrapped(|ui| {
                            let changed = *draft != current;
                            if ui
                                .add_enabled(changed, egui::Button::new("Apply shadow settings"))
                                .clicked()
                            {
                                apply = Some(EditCommand::SetShadowCascades {
                                    scene: self.selected.clone(),
                                    shadow_cascades: *draft,
                                });
                            }
                            if ui
                                .add_enabled(changed, egui::Button::new("Revert changes"))
                                .clicked()
                            {
                                *draft = current;
                            }
                        });
                    }
                });
            });
        if let Some((view, enabled)) = preview
            && let Err(error) = self.set_lighting_preview(view, enabled)
        {
            self.error = Some(format!("{error:#}"));
        }
        if let Some(command) = apply {
            self.execute(command);
        }
    }
}

fn cascade_controls(ui: &mut egui::Ui, draft: &mut Option<ShadowCascadeSettings>) {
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
        ui.horizontal_wrapped(|ui| {
            ui.label("Shadow filter");
            ui.selectable_value(&mut shadows.filter, ShadowFilter::Bilinear, "Bilinear")
                .on_hover_text("Sharper edges with four depth comparisons.");
            ui.selectable_value(&mut shadows.filter, ShadowFilter::Tent, "Tent")
                .on_hover_text("Smooth edges with nine weighted comparisons.");
            ui.selectable_value(&mut shadows.filter, ShadowFilter::Box, "Box")
                .on_hover_text("Original nine equally weighted comparisons.");
        });
        if ui.small_button("Remove cascade settings").clicked() {
            *draft = None;
        }
    } else if ui.button("Add cascade settings").clicked() {
        *draft = Some(ShadowCascadeSettings::default());
    }
}
