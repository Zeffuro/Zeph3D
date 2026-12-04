use std::collections::BTreeMap;

use eframe::egui;
use zeph_asset::SkinAsset;
use zeph_render::{EntityVisual, Project};

use super::{SelectionView, property_row};

pub(super) fn parent_skin<'a>(
    selection: &SelectionView<'_>,
    project: Option<&'a Project>,
) -> Option<&'a SkinAsset> {
    let parent = selection
        .active
        .parent
        .as_deref()
        .and_then(|id| selection.entity(id))?;
    let Some(EntityVisual::Skinned { asset, .. }) = &parent.visual else {
        return None;
    };
    project?.animation_asset(asset)
}

pub(super) fn show(ui: &mut egui::Ui, skin: Option<&SkinAsset>, selected: &mut Option<String>) {
    let mut names = BTreeMap::new();
    if let Some(skin) = skin {
        for index in 0..skin.joints().len() {
            if let Some(name) = skin.joint_name(index) {
                *names.entry(name).or_insert(0_u16) += 1;
            }
        }
    }

    property_row(ui, "Joint", |ui, label| {
        egui::ComboBox::from_id_salt(label)
            .selected_text(selected.as_deref().unwrap_or("Unassigned"))
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                ui.selectable_value(selected, None, "Unassigned");
                for (&name, &count) in &names {
                    if count == 1
                        && ui
                            .selectable_label(selected.as_deref() == Some(name), name)
                            .clicked()
                    {
                        *selected = Some(name.to_owned());
                    }
                }
            })
            .response
            .labelled_by(label);
    });
    if skin.is_none() {
        ui.weak("Load the parent’s skinned asset to choose a joint.");
    } else if let Some(name) = selected.as_deref()
        && names.get(name) != Some(&1)
    {
        ui.weak("The saved joint is missing or ambiguous. Select a unique joint or clear Joint.");
    } else if names.values().all(|count| *count != 1) {
        ui.weak("The parent’s skinned asset needs uniquely named joints.");
    } else {
        ui.weak(
            "Translation and rotation are relative to the joint. Scale sets the box half extents.",
        );
    }
}
