use eframe::egui;
use zeph_render::{editing::RuntimeUiEdit, script_properties::ScriptAssetKind};
use zeph_ui::{Document, Node};

use crate::editor::{
    assets::{AssetBrowser, AssetPicker},
    workbench_inspector::property_row,
};

pub(super) fn controls(
    ui: &mut egui::Ui,
    document: &Document,
    node: &Node,
    pickers: &mut [AssetPicker; 3],
    assets: &AssetBrowser,
) -> Option<RuntimeUiEdit> {
    let name = node.button_appearance.as_deref()?;
    let appearance = document.button_appearances.get(name)?;
    let catalog = assets.script_reference_assets(ScriptAssetKind::Audio);
    let mut sounds = appearance.sounds.clone();
    for ((label, value), picker) in [
        ("Hover sound", &mut sounds.hover),
        ("Focus sound", &mut sounds.focus),
        ("Activation sound", &mut sounds.activate),
    ]
    .into_iter()
    .zip(pickers)
    {
        property_row(ui, label, |ui, row| {
            egui::ComboBox::from_id_salt(label)
                .selected_text(value.as_ref().map_or("None", zeph_asset::AssetId::as_str))
                .show_ui(ui, |ui| {
                    if ui.selectable_label(value.is_none(), "None").clicked() {
                        *value = None;
                        ui.close();
                    }
                    if let Some(selected) = picker.choose(ui, catalog, value.as_ref(), "WAVs") {
                        *value = Some(selected);
                    }
                })
                .response
                .labelled_by(row);
        });
    }
    (sounds != appearance.sounds).then(|| RuntimeUiEdit::SetButtonSounds {
        name: name.into(),
        sounds: Box::new(sounds),
    })
}
