use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::editing::RuntimeUiEdit;
use zeph_ui::Document;

use crate::editor::workbench_inspector::property_row;

use super::PreviewSettings;

pub(super) fn controls(
    ui: &mut egui::Ui,
    document_id: &AssetId,
    document: &Document,
    preview: PreviewSettings,
) -> Option<RuntimeUiEdit> {
    let current = document.reference_resolution;
    let canvas = [preview.width, preview.height];
    let mut fit = current.is_some();
    property_row(ui, "UI scaling", |ui, row| {
        let caption = if fit {
            "Fit to reference"
        } else {
            "Window DPI"
        };
        super::inspector::selector(ui, row, row, caption, |ui| {
            ui.selectable_value(&mut fit, false, "Window DPI");
            ui.selectable_value(&mut fit, true, "Fit to reference");
        });
    });
    let operation = |resolution| RuntimeUiEdit::SetReferenceResolution { resolution };
    if fit != current.is_some() {
        return Some(operation(fit.then_some(canvas)));
    }
    let reference = current?;
    let id = ui.make_persistent_id(("ui-reference-resolution", document_id.as_str()));
    let mut draft = ui
        .data_mut(|data| data.get_temp::<([u32; 2], [u32; 2])>(id))
        .filter(|(original, _)| *original == reference)
        .map_or(reference, |(_, draft)| draft);
    let result = property_row(ui, "Reference size", |ui, _| {
        ui.horizontal_wrapped(|ui| {
            for (dimension, axis) in draft.iter_mut().zip(["W", "H"]) {
                ui.add(
                    egui::DragValue::new(dimension)
                        .prefix(format!("{axis} "))
                        .range(1..=Document::MAX_REFERENCE_DIMENSION),
                );
            }
            if ui
                .add_enabled(reference != draft, egui::Button::new("Apply"))
                .clicked()
            {
                Some(operation(Some(draft)))
            } else if ui
                .add_enabled(
                    reference != canvas,
                    egui::Button::new("Use canvas size").wrap(),
                )
                .clicked()
            {
                Some(operation(Some(canvas)))
            } else {
                None
            }
        })
        .inner
    });
    ui.data_mut(|data| data.insert_temp(id, (reference, draft)));
    ui.weak("Widgets scale to fit. Anchors still use the available screen area.");
    result
}
