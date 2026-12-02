use eframe::egui;

use super::{InspectorAssets, InspectorEdit, property_row};
use crate::editor::{
    assets::{AssetPicker, BrowserKind},
    workbench_inspector::property_section,
};

#[derive(Default)]
pub(super) struct Inspector {
    source: String,
    picker: AssetPicker,
    #[cfg(windows)]
    browse_error: Option<String>,
}

impl Inspector {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        assets: &InspectorAssets<'_>,
        searching: bool,
    ) -> Option<InspectorEdit> {
        let animation = assets.animation.as_ref()?;
        let root = assets.project_root?;
        if animation.playing {
            return None;
        }
        property_section(ui, "External animation clips", false, searching, |ui| {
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
            ui.add_enabled(!self.source.trim().is_empty(),
                    egui::Button::new("Add clips"))
                .on_hover_text("Keep the current playback and state bindings. Choose the added clips in Playback, Locomotion or an Animation State Machine.")
                .clicked().then(|| InspectorEdit::BindClips(self.source.trim().to_owned()))
        }).flatten()
    }
}
