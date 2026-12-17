use eframe::egui;
use zeph_render::{HdrSettings, LightingEnvironment, Scene, SunPreview, editing::EditCommand};

use super::{Editor, LightingDraft, scene};
use crate::editor::assets::{AssetPicker, BrowserKind};

pub(in crate::editor) const SET_ENTITY_HDR: &str = "set_entity_hdr";

impl Editor {
    pub(in crate::editor) fn hdr(&self) -> Option<&HdrSettings> {
        scene(&self.session, &self.selected)?.hdr()
    }

    pub(in crate::editor) fn supports_entity_hdr(&self) -> bool {
        scene(&self.session, &self.selected).is_some_and(Scene::supports_entity_hdr)
    }

    pub(in crate::editor) fn supports_scene_hdr(&self) -> bool {
        scene(&self.session, &self.selected).is_some_and(Scene::supports_scene_hdr)
    }

    pub(in crate::editor) fn viewport_sun(&self) -> Option<SunPreview> {
        if self.play.active() {
            return None;
        }
        let current = self.hdr()?;
        self.hdr_draft
            .at_revision(&self.selected, self.session.revision())
            .and_then(LightingDraft::preview)
            .or_else(|| SunPreview::from_hdr(current))
    }

    pub(in crate::editor) fn lighting_button(&mut self, ui: &mut egui::Ui) {
        let Some(current) = self.hdr() else { return };
        let changed = self
            .hdr_draft
            .at_revision(&self.selected, self.session.revision())
            .is_some_and(|draft| draft.settings != *current);
        let label = if changed { "Lighting *" } else { "Lighting" };
        if ui
            .selectable_label(self.lighting_open, label)
            .on_hover_text(
                "Compare day and night, adjust the sun, sky fill and directional shadows.",
            )
            .clicked()
        {
            self.lighting_open = !self.lighting_open;
        }
    }

    pub(in crate::editor) fn lighting_window(&mut self, ctx: &egui::Context) {
        if !self.lighting_open || self.play.active() || self.hdr().is_none() {
            return;
        }
        let mut open = true;
        let space = ctx.content_rect();
        egui::Window::new("Sun and sky")
            .id(egui::Id::new("lighting-workbench"))
            .default_pos(egui::pos2(space.right() - 294.0, space.top() + 95.0))
            .default_width(264.0)
            .min_width(222.0)
            .max_height((space.height() - 144.0).max(130.0))
            .vscroll(true)
            .open(&mut open)
            .show(ctx, |ui| self.light_controls(ui));
        self.lighting_open = open;
    }

    pub(in crate::editor) fn scene_hdr_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene(&self.session, &self.selected).filter(|s| s.supports_scene_hdr())
        else {
            return;
        };
        let current = scene.hdr();
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut enabled = current.is_some();
        if ui
            .add_enabled(editable, egui::Checkbox::new(&mut enabled, "HDR lighting"))
            .on_hover_text(
                "Use the HDR renderer with exposure and tone mapping. Compatible scenes can also submit larger static meshes with this renderer.",
            )
            .changed()
        {
            self.execute(EditCommand::SetEntityHdr {
                scene: self.selected.clone(),
                hdr: enabled.then(|| Box::new(HdrSettings::default())),
            });
            return;
        }
        if enabled {
            self.light_controls(ui);
        }
    }

    fn light_controls(&mut self, ui: &mut egui::Ui) {
        let Some(current) = scene(&self.session, &self.selected).and_then(Scene::hdr) else {
            return;
        };
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let study = self
            .hdr_draft
            .value(&self.selected, self.session.revision(), || {
                LightingDraft::new(current)
            });
        let before = study.preview();
        let apply = ui.add_enabled_ui(editable, |ui| {
            study.controls(ui, current);
            ui.add_enabled_ui(!study.original, |ui| {
                let draft = &mut study.settings;
                ui.horizontal(|ui| {
                    let label = ui.label("Environment").on_hover_text(
                        "Controls ambient light and reflections. An imported HDR, PNG or JPEG panorama also draws the visible sky.",
                    );
                    let response = egui::ComboBox::from_id_salt("hdr-environment")
                        .selected_text(draft.environment_map.as_ref().map_or_else(
                            || environment_name(draft.environment),
                            zeph_asset::AssetId::as_str,
                        ))
                        .width(ui.available_width())
                        .truncate()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show_ui(ui, |ui| {
                            for environment in
                                [LightingEnvironment::Studio, LightingEnvironment::Courtyard]
                            {
                                let active = draft.environment_map.is_none()
                                    && draft.environment == environment;
                                if ui
                                    .selectable_label(active, environment_name(environment))
                                    .clicked()
                                {
                                    draft.environment = environment;
                                    draft.environment_map = None;
                                    ui.close();
                                    return;
                                }
                            }
                            if let Some(asset) = self.environment_picker.choose(
                                ui,
                                self.assets.environments(),
                                draft.environment_map.as_ref(),
                                "cooked environments",
                            ) {
                                draft.environment_map = Some(asset);
                            }
                        })
                        .response
                        .labelled_by(label.id);
                    if let Some(asset) = AssetPicker::drop_on(
                        ui,
                        &response,
                        self.document.as_ref().map(crate::editor::Document::root),
                        |drop| drop.kind == BrowserKind::Environment && self.assets.environments().contains(&drop.id),
                    ) {
                        draft.environment_map = Some(asset);
                    }
                });
                if draft.environment != current.environment || draft.environment_map != current.environment_map {
                    ui.weak("The environment changes on Apply.");
                }
            });
            study.actions(ui, current)
        }).inner;
        if before != study.preview() {
            self.preview_pending = true;
            ui.ctx().request_repaint();
        }
        if apply {
            let hdr = Some(Box::new(study.settings.clone()));
            self.execute(EditCommand::SetEntityHdr {
                scene: self.selected.clone(),
                hdr,
            });
        }
    }
}

fn environment_name(environment: LightingEnvironment) -> &'static str {
    match environment {
        LightingEnvironment::Studio => "Studio",
        LightingEnvironment::Courtyard => "Courtyard",
    }
}
