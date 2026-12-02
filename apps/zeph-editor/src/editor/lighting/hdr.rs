use eframe::egui;
use zeph_render::{HdrSettings, LightingEnvironment, Scene, editing::EditCommand};

use super::{Editor, number, scene};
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
        let Some(current) = current else {
            return;
        };
        let draft = self
            .hdr_draft
            .value(&self.selected, self.session.revision(), || current.clone());
        let apply = ui
            .add_enabled_ui(editable, |ui| {
                number(
                    ui,
                    "Exposure (EV)",
                    &mut draft.exposure_ev,
                    -8.0..=8.0,
                    0.05,
                );
                number(
                    ui,
                    "Sun intensity",
                    &mut draft.sun_intensity,
                    0.0..=100.0,
                    0.05,
                );
                let mut fixed_sun = draft.sun_direction.is_some();
                if ui.checkbox(&mut fixed_sun, "Set sun direction").changed() {
                    draft.sun_direction = fixed_sun.then_some([-0.5, 0.75, -0.43]);
                }
                if let Some(direction) = &mut draft.sun_direction {
                    ui.horizontal_wrapped(|ui| {
                        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(direction) {
                            crate::editor::theme::axis_drag(
                                ui,
                                axis,
                                egui::DragValue::new(value).speed(0.01).range(-1.0..=1.0),
                            );
                        }
                    });
                }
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
                ui.horizontal_wrapped(|ui| {
                    let changed = draft != current;
                    let apply = ui
                        .add_enabled(changed, egui::Button::new("Apply HDR settings"))
                        .clicked();
                    if ui
                        .add_enabled(changed, egui::Button::new("Revert changes"))
                        .clicked()
                    {
                        draft.clone_from(current);
                    }
                    apply
                })
                .inner
            })
            .inner;
        if apply {
            let hdr = Some(Box::new(draft.clone()));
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
