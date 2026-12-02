use anyhow::Context;
use eframe::egui;
use zeph_editor::extensions::{
    Contribution, ContributionRole, DrawPanel, PanelAction, PanelContext, PanelId,
    package::EditorTool,
};

use super::{Editor, Panel};

pub(super) fn marker_tools(ui: &mut egui::Ui, context: PanelContext<'_>) -> Option<&'static str> {
    let marker = "showcase-tools/insert-marker";
    let recipe = "showcase-tools/register-signal-recipe";
    let insert = context.action_button(ui, marker);
    let register = context.action_button(ui, recipe);
    if context.project.recipes().contains_key("showcase-signal") {
        ui.weak("Showcase Signal is in the recipe library.");
    }
    insert
        .then_some(marker)
        .or_else(|| register.then_some(recipe))
}

pub(super) fn scene_summary(ui: &mut egui::Ui, context: PanelContext<'_>) -> Option<&'static str> {
    draw_scene_summary(ui, context.project, context.scene, context.selected_entity);
    None
}

fn draw_scene_summary(
    ui: &mut egui::Ui,
    project: &zeph_render::Project,
    scene_id: &str,
    selected_entity: Option<&str>,
) {
    let Ok(index) = project.scene_index(Some(scene_id)) else {
        return;
    };
    let scene = &project.scenes[index];
    ui.heading(&scene.title);
    ui.label(format!("Scene ID: {scene_id}"));
    if let Some(entities) = scene.entities() {
        ui.label(format!("Entities: {}", entities.entities.len()));
    }
    if let Some(entity) = selected_entity {
        ui.label(format!("Selected entity: {entity}"));
    }
}

impl Editor {
    pub(in crate::editor) fn extension_panels(&mut self, ui: &mut egui::Ui) {
        let mut selected = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for panel in self.extensions.registry.active() {
                let ContributionRole::Panel { draw } = panel.role else {
                    continue;
                };
                let request = egui::CollapsingHeader::new(panel.label)
                    .id_salt(panel.id)
                    .default_open(true)
                    .show(ui, |ui| self.draw_plugin_panel(ui, panel, draw))
                    .body_returned
                    .flatten();
                if let Some(id) = request {
                    selected = Some((panel, id));
                }
            }
        });
        if let Some((panel, id)) = selected {
            self.invoke_panel_action(panel, id);
        }
    }

    pub(in crate::editor) fn extension_dock(&mut self, ui: &mut egui::Ui, id: PanelId) {
        if let Some(package) = self.extensions.packages.dock(id) {
            let command = package.editor.command;
            let tool = package.editor.tool;
            let reason = self.package_action_unavailable(tool);
            let (clicked, reveal) = egui::ScrollArea::vertical()
                .show(ui, |ui| {
                    if tool == EditorTool::SceneTools {
                        draw_scene_summary(
                            ui,
                            self.session.project(),
                            &self.selected,
                            self.entities.selected(),
                        );
                    }
                    let response = ui.add_enabled(
                        reason.is_none(),
                        egui::Button::new(package.editor.command_label.as_str()),
                    );
                    let clicked = if let Some(reason) = reason {
                        response.on_disabled_hover_text(reason).clicked()
                    } else {
                        response.clicked()
                    };
                    let reveal = tool == EditorTool::AssetReview
                        && self.assets.draw_asset_review_sources(ui);
                    (clicked, reveal)
                })
                .inner;
            if reveal {
                self.extensions.panel_focus = Some((id, Panel::Assets));
            }
            if clicked && let Err(error) = self.invoke_action(command.as_str(), None) {
                self.error = Some(format!("{error:#}"));
            }
            return;
        }
        let Some(panel) = self.extensions.dock_panel(id) else {
            return;
        };
        let ContributionRole::DockPanel { draw } = panel.role else {
            return;
        };
        let action = egui::ScrollArea::vertical()
            .show(ui, |ui| self.draw_plugin_panel(ui, panel, draw))
            .inner;
        if let Some(id) = action {
            self.invoke_panel_action(panel, id);
        }
    }

    fn draw_plugin_panel(
        &self,
        ui: &mut egui::Ui,
        panel: &Contribution,
        draw: DrawPanel,
    ) -> Option<&'static str> {
        let action = |id: &str| self.panel_action(panel, id);
        draw(
            ui,
            PanelContext {
                project: self.session.project(),
                scene: &self.selected,
                selected_entity: self.entities.selected(),
                action: &action,
            },
        )
    }

    fn invoke_panel_action(&mut self, panel: &Contribution, id: &str) {
        let result = self
            .panel_action(panel, id)
            .with_context(|| format!("Plugin panel {} cannot invoke {id}", panel.id))
            .and_then(|_| self.invoke_action(id, None));
        if let Err(error) = result {
            self.error = Some(format!("{error:#}"));
        }
    }

    pub(super) fn panel_action(&self, panel: &Contribution, id: &str) -> Option<PanelAction> {
        if id.split_once('/')?.0 != panel.id.split_once('/')?.0 {
            return None;
        }
        let entry = self.extensions.registry.find(id)?;
        matches!(entry.role, ContributionRole::Action { .. }).then(|| PanelAction {
            label: entry.label,
            unavailable: self.extension_unavailable(entry),
        })
    }
}
