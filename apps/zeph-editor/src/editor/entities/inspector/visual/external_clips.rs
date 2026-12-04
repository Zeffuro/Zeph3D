use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::EntityVisual;

use super::{InspectorAssets, InspectorEdit, property_row};
use crate::editor::{
    assets::{AssetPicker, BrowserKind},
    workbench_inspector::property_section,
};

mod retarget;

#[derive(Default)]
pub(super) struct Inspector {
    source: String,
    picker: AssetPicker,
    retarget: Option<Box<retarget::Dialog>>,
    #[cfg(windows)]
    browse_error: Option<String>,
}

impl Inspector {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        assets: &InspectorAssets<'_>,
        visual: &Option<EntityVisual>,
        searching: bool,
    ) -> Option<InspectorEdit> {
        let animation = assets.animation.as_ref()?;
        let root = assets.project_root?;
        if animation.playing {
            return None;
        }
        let binding = property_section(ui, "External animation clips", false, searching, |ui| {
            ui.weak("Add named clips from a matching rig to a new copy of this visual's animation asset.");
            property_row(ui, "Clip source", |ui, label| {
                let field = ui.add(egui::TextEdit::singleline(&mut self.source)
                    .hint_text("glTF file path or animation asset")
                    .desired_width(f32::INFINITY)).labelled_by(label);
                if let Some(id) = AssetPicker::drop_on(ui, &field, Some(root), |drop|
                    drop.kind == BrowserKind::Animation && animation.catalog.contains(&drop.id))
                {
                    self.source = id.to_string();
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.menu_button("From Assets", |ui| {
                    if let Some(id) = self.picker.choose(ui, animation.catalog, None, "animations") {
                        self.source = id.to_string();
                        ui.close();
                    }
                });
                #[cfg(windows)]
                if ui.button("Browse…").clicked() {
                    self.browse_error = None;
                    match crate::platform::browse_clip_source(root) {
                        Ok(Some(file)) => self.source = file.to_string_lossy().into_owned(),
                        Ok(None) => {}
                        Err(error) => self.browse_error = Some(format!("{error:#}")),
                    }
                }
            });
            #[cfg(windows)]
            if let Some(error) = &self.browse_error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            let donor = AssetId::parse(self.source.trim()).ok()
                .filter(|id| animation.catalog.contains(id));
            let target = match visual {
                Some(EntityVisual::Skinned { asset, .. }) => animation.project.animation_asset(asset),
                _ => None,
            };
            ui.horizontal_wrapped(|ui| {
                let bind = ui.add_enabled(!self.source.trim().is_empty(), egui::Button::new("Add clips"))
                    .on_hover_text("Keep the current playback and state bindings. Choose the added clips in Playback, Locomotion or an Animation State Machine.")
                    .clicked();
                if ui.add_enabled(donor.is_some() && target.is_some(), egui::Button::new("Retarget clip…"))
                    .on_disabled_hover_text("Choose an imported donor animation with From Assets.")
                    .clicked()
                    && let (Some(donor), Some(target)) = (donor, target)
                {
                    self.retarget = Some(Box::new(retarget::Dialog::new(ui.ctx().clone(), root, donor, target)));
                }
                bind.then(|| InspectorEdit::BindClips(self.source.trim().to_owned()))
            }).inner
        }).flatten();
        let mut retargeted = None;
        if let Some(dialog) = &mut self.retarget {
            let (open, edit) = dialog.show(ui.ctx());
            retargeted = edit;
            if !open {
                self.retarget = None;
            }
        }
        retargeted.or(binding)
    }
}
