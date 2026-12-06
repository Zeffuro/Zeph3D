use eframe::egui;
use zeph_ui::Widget;

use super::{
    HierarchyReveal, document_for_scene, inspector::layer_label, navigation::Destination, pages,
};
use crate::editor::{Editor, actions::TEST_UI};

impl Editor {
    pub(in crate::editor) fn ui_canvas_toolbar(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut settings) = self.runtime_ui_preview() else {
            return false;
        };
        let Some((document_id, document)) = document_for_scene(&self.session, &self.selected)
        else {
            return false;
        };
        let original = settings;
        let original_section_defaults = self.ui_preview_section_defaults();
        let mut section_defaults = original_section_defaults;
        ui.heading("UI Canvas");
        let project = self.session.project();
        let uses = super::attachment::document_scenes(project, document_id)
            .take(2)
            .count();
        let title = if super::attachment::document_is_shared(project, document_id, uses) {
            "Shared UI"
        } else {
            "UI document"
        };
        let summary = format!("{title} ({document_id})");
        ui.add(egui::Label::new(egui::RichText::new(&summary).weak()).truncate())
            .on_hover_text(summary);
        ui.add_enabled_ui(self.scene_navigation_enabled(), |ui| {
            egui::ComboBox::from_id_salt("canvas-page")
                .selected_text(layer_label(settings.layer))
                .show_ui(ui, |ui| {
                    for layer in pages::layers(document) {
                        ui.selectable_value(&mut settings.layer, layer, layer_label(layer));
                    }
                    let mut unused = pages::empty_system_pages(document).peekable();
                    if unused.peek().is_some() {
                        ui.separator();
                        ui.weak("Empty system pages");
                        for layer in unused {
                            ui.selectable_value(&mut settings.layer, layer, layer_label(layer));
                        }
                    }
                })
                .response
                .on_hover_text("Page to design");
            let mut size = [settings.width, settings.height];
            egui::ComboBox::from_id_salt("canvas-resolution")
                .selected_text(size_label(size))
                .show_ui(ui, |ui| {
                    for extent in [
                        [640, 480],
                        [960, 600],
                        [1280, 720],
                        [640, 960],
                        [1920, 1080],
                        [3440, 1440],
                        [3840, 2160],
                    ] {
                        ui.selectable_value(&mut size, extent, size_label(extent));
                    }
                })
                .response
                .on_hover_text("Canvas resolution");
            [settings.width, settings.height] = size;
            if size != [original.width, original.height] {
                for (axis, extent) in size.into_iter().enumerate() {
                    let start = settings.insets[axis].min(extent as f32 - 1.0);
                    settings.insets[axis] = start;
                    settings.insets[axis + 2] =
                        settings.insets[axis + 2].min(extent as f32 - start - 1.0);
                }
            }
            if document
                .nodes
                .iter()
                .any(|node| matches!(node.kind, Widget::Section { .. }))
            {
                egui::ComboBox::from_id_salt("canvas-sections")
                    .selected_text(section_mode_label(section_defaults))
                    .show_ui(ui, |ui| {
                        for authored in [false, true] {
                            ui.selectable_value(
                                &mut section_defaults,
                                authored,
                                section_mode_label(authored),
                            );
                        }
                    })
                    .response
                    .on_hover_text(
                        "Preview all section contents or the initial open and closed states",
                    );
            }
        });
        if settings != original && self.finish_ui_widget_input(ui.ctx()) {
            match self.set_ui_preview(Some(settings)) {
                Ok(()) if settings.layer != original.layer => {
                    self.entities.clear_selection();
                    self.ui_authoring.reveal_hierarchy_page = Some(HierarchyReveal::Selection);
                }
                Ok(()) => {}
                Err(error) => self.error = Some(format!("UI Canvas: {error:#}")),
            }
        }
        if section_defaults != original_section_defaults
            && self.finish_ui_widget_input(ui.ctx())
            && let Err(error) = self.set_ui_preview_section_defaults(section_defaults)
        {
            self.error = Some(format!("UI Canvas: {error:#}"));
        }
        if ui
            .button("UI Document")
            .on_hover_text("Edit scaling and startup pages, and see where this UI is used")
            .clicked()
            && self.finish_ui_widget_input(ui.ctx())
        {
            if let Err(error) = self.navigate_ui_document(Destination::Document) {
                self.error = Some(format!("UI Document: {error:#}"));
            } else {
                Self::request_ui_inspector(ui.ctx());
            }
        }
        if ui
            .add_enabled(
                self.scene_navigation_enabled(),
                egui::Button::new("Test UI"),
            )
            .on_hover_text("Run the UI from its startup page at this canvas size")
            .clicked()
            && self.finish_ui_widget_input(ui.ctx())
            && let Err(error) = self.start_action(TEST_UI, ui.ctx())
        {
            self.error = Some(format!("Test UI: {error:#}"));
        }
        self.ui_authoring.canvas_view.toolbar(ui);
        true
    }
}

fn size_label([width, height]: [u32; 2]) -> String {
    format!("{width} × {height}")
}

fn section_mode_label(authored: bool) -> &'static str {
    if authored {
        "Initial section states"
    } else {
        "Expand all sections"
    }
}
