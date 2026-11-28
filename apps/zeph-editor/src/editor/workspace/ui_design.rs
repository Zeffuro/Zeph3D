use super::{EditorApp, Panel, Result, egui};
use crate::editor::ui_authoring::WidgetSelection;

impl EditorApp {
    pub(super) fn open_runtime_ui_tool(&mut self, widget: Option<WidgetSelection>) -> Result<()> {
        self.editor.ensure_scene_navigation()?;
        self.activate_panel(Panel::Hierarchy)?;
        self.set_panel_visible(Panel::RuntimeUi, false)?;
        self.activate_panel(Panel::Inspector)?;
        self.activate_panel(Panel::Viewport)?;
        let project = self.editor.session.project();
        if project
            .scene_index(Some(&self.editor.selected))
            .is_ok_and(|index| project.scenes[index].has_runtime_ui())
        {
            self.editor.open_ui_authoring()?;
        } else {
            self.editor.inspect_new_ui_document();
        }
        if let Some(widget) = widget {
            self.editor.select_ui_widget(Some(widget))?;
        } else {
            self.editor.entities.clear_selection();
        }
        Ok(())
    }

    pub(super) fn editor_mode_switch(&mut self, ui: &mut egui::Ui) {
        let design = self.editor.ui_design_active();
        ui.add_enabled_ui(self.editor.scene_navigation_enabled(), |ui| {
            let scene_clicked = ui.selectable_label(!design, "Scene").clicked();
            let design_clicked = ui.selectable_label(design, "UI Design").clicked();
            let result = if scene_clicked && design && self.editor.finish_ui_widget_input(ui.ctx())
            {
                self.editor
                    .set_ui_preview(None)
                    .and_then(|()| self.activate_panel(Panel::Inspector))
                    .and_then(|()| self.activate_panel(Panel::Viewport))
            } else if design_clicked {
                self.open_runtime_ui_tool(None)
            } else {
                Ok(())
            };
            if let Err(error) = result {
                self.editor.error = Some(format!("Switch editor mode: {error:#}"));
            }
        });
    }
}
