use std::path::{Path, PathBuf};

use eframe::egui;
use zeph_render::ProjectBranding;

use crate::editor::workbench_inspector::property_row;

#[derive(Default)]
pub(super) struct Panel {
    document: PathBuf,
    committed: ProjectBranding,
    title: String,
    icon: String,
    error: Option<String>,
}

impl Panel {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        document: &Path,
        root: &Path,
        branding: &ProjectBranding,
    ) -> Option<ProjectBranding> {
        if self.document != document || &self.committed != branding {
            self.document = document.to_owned();
            self.committed = branding.clone();
            self.title = branding.window_title.clone().unwrap_or_default();
            self.icon = branding.icon.clone().unwrap_or_default();
            self.error = None;
        }
        property_row(ui, "Game window title", |ui, label| {
            ui.add(
                egui::TextEdit::singleline(&mut self.title)
                    .hint_text("Project title")
                    .char_limit(160)
                    .desired_width(ui.available_width()),
            )
            .labelled_by(label);
        });
        property_row(ui, "Game icon", |ui, label| {
            ui.add(
                egui::TextEdit::singleline(&mut self.icon)
                    .hint_text("Built-in Zeph3D icon")
                    .char_limit(240)
                    .desired_width(ui.available_width()),
            )
            .labelled_by(label);
        });
        ui.weak("Use a square PNG under the project's assets folder.");
        #[cfg(windows)]
        if ui.button("Choose PNG…").clicked() {
            match crate::platform::browse_branding_icon(root) {
                Ok(Some(icon)) => {
                    self.icon = icon;
                    self.error = None;
                }
                Ok(None) => {}
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
        let draft = ProjectBranding {
            window_title: optional_text(&self.title),
            icon: optional_text(&self.icon),
        };
        if ui
            .add_enabled(&draft != branding, egui::Button::new("Apply branding"))
            .clicked()
        {
            match draft.read_icon(root) {
                Ok(_) => {
                    self.error = None;
                    return Some(draft);
                }
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        None
    }
}

fn optional_text(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}
