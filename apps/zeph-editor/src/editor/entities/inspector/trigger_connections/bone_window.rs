use std::collections::BTreeMap;

use eframe::egui;
use zeph_asset::SkinAsset;
use zeph_render::components::BoneTriggerWindow;

use super::property_row;

pub(super) fn show(
    ui: &mut egui::Ui,
    skin: Option<&SkinAsset>,
    window: &mut Option<BoneTriggerWindow>,
) {
    let mut clips = BTreeMap::new();
    if let Some(skin) = skin {
        for (index, clip) in skin.clips().iter().enumerate() {
            if let Some(name) = skin.clip_name(index) {
                clips
                    .entry(name)
                    .and_modify(|duration| *duration = None)
                    .or_insert(Some(clip.duration));
            }
        }
    }
    clips.retain(|_, duration| duration.is_some_and(|duration| duration > 0.0));

    property_row(ui, "Activation", |ui, label| {
        egui::ComboBox::from_id_salt(label)
            .selected_text(if window.is_some() {
                "Animation window"
            } else {
                "Always"
            })
            .show_ui(ui, |ui| {
                if ui.selectable_label(window.is_none(), "Always").clicked() {
                    *window = None;
                }
                let first_clip = clips.first_key_value();
                if ui
                    .add_enabled(
                        first_clip.is_some() || window.is_some(),
                        egui::Button::selectable(window.is_some(), "Animation window"),
                    )
                    .clicked()
                    && window.is_none()
                    && let Some((&name, &Some(duration))) = first_clip
                {
                    *window = Some(full_clip(name, duration));
                }
            })
            .response
            .labelled_by(label);
    });

    let Some(window) = window else {
        if clips.is_empty() {
            ui.weak("Animation windows need a uniquely named clip on the parent rig.");
        }
        return;
    };
    property_row(ui, "Clip", |ui, label| {
        egui::ComboBox::from_id_salt(label)
            .selected_text(window.clip.as_str())
            .width(ui.available_width())
            .truncate()
            .show_ui(ui, |ui| {
                for (&name, &duration) in &clips {
                    if let Some(duration) = duration
                        && ui.selectable_label(window.clip == name, name).clicked()
                        && window.clip != name
                    {
                        *window = full_clip(name, duration);
                    }
                }
            })
            .response
            .labelled_by(label);
    });
    let Some(duration) = clips.get(window.clip.as_str()).copied().flatten() else {
        ui.weak("The saved clip is unavailable. Select a unique clip or choose Always.");
        return;
    };
    property_row(ui, "Duration", |ui, label| {
        ui.label(format!("{duration} s")).labelled_by(label);
    });
    property_row(ui, "Start", |ui, label| {
        ui.add(
            egui::DragValue::new(&mut window.start_seconds)
                .range(0.0..=window.end_seconds.next_down())
                .speed(0.01)
                .update_while_editing(false)
                .suffix(" s"),
        )
        .labelled_by(label);
    });
    property_row(ui, "End", |ui, label| {
        ui.add(
            egui::DragValue::new(&mut window.end_seconds)
                .range(window.start_seconds.next_up()..=duration)
                .speed(0.01)
                .update_while_editing(false)
                .suffix(" s"),
        )
        .labelled_by(label);
    });
}

fn full_clip(name: &str, duration: f32) -> BoneTriggerWindow {
    BoneTriggerWindow {
        clip: name.into(),
        start_seconds: 0.0,
        end_seconds: duration,
    }
}
