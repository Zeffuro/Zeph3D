use std::mem::discriminant;

use eframe::egui;

use super::{NewProject, Template};

pub(super) fn select(ui: &mut egui::Ui, draft: &mut NewProject) {
    ui.label("Template");
    for row in [
        [
            (Template::Blank, "Blank 3D", "Empty scene"),
            (Template::Blank2d, "Blank 2D", "XY scene"),
        ],
        [
            (
                Template::Character {
                    jump_enabled: false,
                },
                "Third Person",
                "Playable course",
            ),
            (Template::TopDown2d, "Top-Down 2D", "Playable room"),
        ],
    ] {
        ui.columns(2, |columns| {
            for (ui, (template, title, contents)) in columns.iter_mut().zip(row) {
                card(ui, draft, template, title, contents);
            }
        });
    }
    card(
        ui,
        draft,
        Template::PaperGrove,
        "Paper Grove Trail",
        "Playable 2.5D example",
    );
    ui.add_space(4.0);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 36.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.weak(match draft.template {
                Template::Blank => "Start with an empty 3D scene. Add 2D or 3D scenes anytime.",
                Template::Blank2d => {
                    "Start with an empty XY scene. Add 2D or 3D scenes anytime."
                }
                Template::TopDown2d => {
                    "Guide a robot around a barrier to the relay. Edit the sprites, collisions, and camera in the Hierarchy."
                }
                Template::PaperGrove => "Walk to the red flag. Edit the paper sprites, 3D scenery, and finish trigger.",
                Template::Character { .. } => "Play a course and edit its objective in the Hierarchy.",
            });
            if let Template::Character { jump_enabled } = &mut draft.template {
                ui.checkbox(jump_enabled, "Enable Jump")
                    .on_hover_text("Space makes the player jump. You can change this in the Character Controller Inspector.");
            }
        },
    );
}

fn card(
    ui: &mut egui::Ui,
    draft: &mut NewProject,
    template: Template,
    title: &str,
    contents: &str,
) {
    let selected = discriminant(&draft.template) == discriminant(&template);
    let button = egui::Button::new(format!("{title}\n{contents}")).selected(selected);
    if ui.add_sized([ui.available_width(), 48.0], button).clicked() && !selected {
        draft.choose_template(template);
    }
}
