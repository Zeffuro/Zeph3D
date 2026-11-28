use eframe::egui;

use super::Template;

pub(super) fn select(ui: &mut egui::Ui, current: &mut Template) {
    ui.label("Template");
    ui.columns(2, |columns| {
        for (ui, (template, title, contents)) in columns.iter_mut().zip([
            (Template::Blank, "Blank 3D", "Empty scene"),
            (Template::Character, "Third Person", "Playable course"),
        ]) {
            let button =
                egui::Button::new(format!("{title}\n{contents}")).selected(*current == template);
            if ui.add_sized([ui.available_width(), 48.0], button).clicked() {
                *current = template;
            }
        }
    });
    ui.add_space(4.0);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 36.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.weak(match current {
                Template::Blank => "Start with an empty Hierarchy and build your own scene.",
                Template::Character => {
                    "Includes a camera-relative controller, ramps, pickups, checkpoints, and a HUD. Press Play to try the course."
                }
            });
        },
    );
}
