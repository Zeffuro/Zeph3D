use eframe::egui;
use zeph_ui::Widget;

use super::{
    HierarchyReveal, attached_document, inspector::layer_label, navigation::Destination, pages,
};
use crate::editor::{
    Editor,
    actions::TEST_UI,
    scene_browser::{scene_caption, scene_title_collides},
};

impl Editor {
    pub(in crate::editor) fn ui_canvas_toolbar(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut settings) = self.runtime_ui_preview() else {
            return false;
        };
        let Some((scene, document_id, document)) = attached_document(&self.session, &self.selected)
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
            "UI Document"
        };
        let disambiguate = scene_title_collides(scene, &project.scenes);
        let caption = scene_caption(scene, disambiguate);
        let scene_help = format!("Edit the UI attachment and startup page for {caption}");
        let document_help =
            format!("{title} ({document_id}). Edit document settings and see where it is used.");
        let mut destination = None;
        ui.add_enabled_ui(self.scene_navigation_enabled(), |ui| {
            let mut visible_caption = caption.as_ref();
            if disambiguate {
                let text_width = ui.available_width() - 2.0 * ui.spacing().button_padding.x;
                let galley = egui::WidgetText::from(caption.as_ref()).into_galley(
                    ui,
                    Some(egui::TextWrapMode::Truncate),
                    text_width.max(0.0),
                    egui::TextStyle::Button,
                );
                if galley.elided {
                    visible_caption = &scene.id;
                }
            }
            let scene_crumb = ui.add(egui::Button::new(visible_caption).small().truncate());
            ui.ctx().accesskit_node_builder(scene_crumb.id, |node| {
                node.set_label(caption.as_ref());
                node.set_description(scene_help.as_str());
            });
            if scene_crumb.on_hover_text(&scene_help).clicked() {
                destination = Some(Destination::Context);
            }
            ui.separator();
            let document_crumb = ui.small_button(title);
            ui.ctx().accesskit_node_builder(document_crumb.id, |node| {
                node.set_label("UI Document");
                node.set_description(document_help.as_str());
            });
            if document_crumb.on_hover_text(&document_help).clicked() {
                destination = Some(Destination::Document);
            }
            ui.separator();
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
        if let Some(destination) = destination
            && self.finish_ui_widget_input(ui.ctx())
        {
            if let Err(error) = self.navigate_ui_document(destination) {
                self.error = Some(format!("UI Canvas: {error:#}"));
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
