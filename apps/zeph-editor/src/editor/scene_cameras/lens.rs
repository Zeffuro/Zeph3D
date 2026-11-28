use eframe::egui;
use zeph_render::{CameraPose, EditorProjection};

const LEGACY_FOV: f32 = 0.8 * 180.0 / std::f32::consts::PI;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Lens {
    projection: EditorProjection,
    fov: Option<f32>,
    height: Option<f32>,
}

impl Lens {
    fn from_pose(pose: CameraPose) -> Self {
        Self {
            projection: pose.projection,
            fov: pose.fov_y_degrees,
            height: pose.orthographic_height,
        }
    }

    pub(super) fn write_to(self, pose: &mut CameraPose) {
        pose.projection = self.projection;
        pose.fov_y_degrees = self.fov;
        pose.orthographic_height = self.height;
    }
}

pub(super) fn settings(ui: &mut egui::Ui, pose: CameraPose) -> Option<Lens> {
    let id = ui.make_persistent_id("camera-lens");
    let current = Lens::from_pose(pose);
    let mut draft = ui
        .data(|data| data.get_temp::<(Lens, Lens)>(id))
        .filter(|(original, _)| *original == current)
        .map_or(current, |(_, draft)| draft);
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(
            &mut draft.projection,
            EditorProjection::Perspective,
            "Perspective",
        );
        ui.selectable_value(
            &mut draft.projection,
            EditorProjection::Orthographic,
            "Orthographic",
        );
    });
    match draft.projection {
        EditorProjection::Perspective => {
            optional_number(
                ui,
                "Vertical FoV",
                &mut draft.fov,
                LEGACY_FOV,
                5.0..=150.0,
                "°",
            );
        }
        EditorProjection::Orthographic => {
            optional_number(
                ui,
                "Orthographic height",
                &mut draft.height,
                2.0 * pose.distance * 0.4_f32.tan(),
                0.01..=1.0e12,
                " m",
            );
        }
    }
    if ui
        .add_enabled(draft != current, egui::Button::new("Apply lens"))
        .clicked()
    {
        ui.data_mut(|data| data.remove::<(Lens, Lens)>(id));
        Some(draft)
    } else {
        if draft != current {
            ui.data_mut(|data| data.insert_temp(id, (current, draft)));
        } else {
            ui.data_mut(|data| data.remove::<(Lens, Lens)>(id));
        }
        None
    }
}

fn optional_number(
    ui: &mut egui::Ui,
    label: &str,
    authored: &mut Option<f32>,
    default: f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) {
    ui.horizontal_wrapped(|ui| {
        let label = ui.label(label);
        let mut value = authored.unwrap_or(default);
        if ui
            .add(
                egui::DragValue::new(&mut value)
                    .speed(0.1)
                    .range(range)
                    .clamp_existing_to_range(false)
                    .suffix(suffix),
            )
            .labelled_by(label.id)
            .changed()
        {
            *authored = Some(value);
        }
        if ui
            .add_enabled(authored.is_some(), egui::Button::new("Reset").small())
            .on_hover_text("Use automatic framing")
            .clicked()
        {
            *authored = None;
        }
    });
}
