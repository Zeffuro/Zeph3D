use eframe::egui;
use glam::Vec3;
use zeph_render::EditorAxisView::{self, *};

pub(in crate::editor) struct Axis {
    pub vector: Vec3,
    pub forward: (EditorAxisView, &'static str, &'static str),
    pub reverse: (EditorAxisView, &'static str, &'static str),
}

pub(in crate::editor) const AXES: [Axis; 3] = [
    Axis {
        vector: Vec3::X,
        forward: (Right, "Right", "+X"),
        reverse: (Left, "Left", "-X"),
    },
    Axis {
        vector: Vec3::Y,
        forward: (Top, "Top", "+Y"),
        reverse: (Bottom, "Bottom", "-Y"),
    },
    Axis {
        vector: Vec3::Z,
        forward: (Front, "Front", "+Z"),
        reverse: (Back, "Back", "-Z"),
    },
];

pub(in crate::editor) const RING_DIRECTIONS: [egui::Vec2; 3] = [
    egui::vec2(0.866, -0.5),
    egui::vec2(0.0, -1.0),
    egui::vec2(-0.866, -0.5),
];

pub(super) fn show(ui: &mut egui::Ui, active: Option<EditorAxisView>) -> Option<EditorAxisView> {
    let (area, _) = ui.allocate_exact_size(egui::vec2(164.0, 136.0), egui::Sense::hover());
    let center = area.center();
    let radius = 46.0;
    let colors = super::super::theme::rgb_channels(ui);
    let ring = egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
    ui.painter().circle_stroke(center, radius, ring);
    let mut selected = None;
    for ((axis, vector), color) in AXES.into_iter().zip(RING_DIRECTIONS).zip(colors) {
        let offset = radius * vector;
        ui.painter()
            .line_segment([center - offset, center + offset], ring);
        for (point, (view, label, _)) in [
            (center + offset, axis.forward),
            (center - offset, axis.reverse),
        ] {
            let button = egui::Rect::from_center_size(point, egui::vec2(52.0, 22.0));
            let label = egui::RichText::new(label).color(color);
            if ui
                .put(
                    button,
                    egui::Button::selectable(active == Some(view), label),
                )
                .clicked()
            {
                selected = Some(view);
            }
        }
    }
    selected
}
