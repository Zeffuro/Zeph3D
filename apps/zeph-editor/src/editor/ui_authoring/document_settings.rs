use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{Project, RuntimeUiMode, Scene};
use zeph_ui::Document;

use super::{
    Authoring, PanelAction, attachment, inspector, pages, scaling, scene_startup_page,
    startup_preview,
};
use crate::editor::scene_browser::{scene_caption, scene_title_collides};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DocumentSection {
    Document,
    Scene,
}

impl Authoring {
    pub(super) fn document_options(
        &mut self,
        ui: &mut egui::Ui,
        scene: &Scene,
        document_id: &AssetId,
        document: &Document,
        project: &Project,
    ) -> Option<PanelAction> {
        let width = ui
            .available_rect_before_wrap()
            .intersect(ui.clip_rect())
            .width();
        ui.set_max_width(width.max(0.0));
        let reveal = self.reveal_document_section.take();
        let settings = self
            .settings
            .unwrap_or_else(|| startup_preview(scene_startup_page(scene, document)));
        let uses = attachment::document_scenes(project, document_id);
        let count = uses.clone().count();
        let shared = attachment::document_is_shared(project, document_id, count);
        let heading = ui.strong(if shared {
            "Shared document"
        } else {
            "Document settings"
        });
        if reveal == Some(DocumentSection::Document) {
            heading.scroll_to_me(Some(egui::Align::TOP));
        }
        ui.add(
            egui::Label::new(egui::RichText::new(document_id.as_str()).monospace().weak()).wrap(),
        );
        if count > 1 {
            let titles = uses
                .map(|scene| scene_caption(scene, scene_title_collides(scene, &project.scenes)))
                .collect::<Vec<_>>()
                .join("\n");
            let usage = ui.label(format!("Document edits apply to {count} scenes."));
            ui.ctx().accesskit_node_builder(usage.id, |node| {
                node.set_description(titles.as_str());
            });
            usage.on_hover_text(titles);
        } else if shared {
            ui.label("Document edits apply to scenes using Project Default UI.");
        }
        if let Some(edit) = scaling::controls(ui, document_id, document, settings) {
            return Some(PanelAction::Edit(edit));
        }
        if let Some(action) = self.page.controls(ui, document, settings.layer) {
            return Some(action);
        }
        if let Some(edit) = inspector::layer_focus(ui, document, settings.layer) {
            return Some(PanelAction::Edit(edit));
        }

        ui.separator();
        let caption = scene_caption(scene, scene_title_collides(scene, &project.scenes));
        let heading = ui.strong("This scene");
        ui.ctx().accesskit_node_builder(heading.id, |node| {
            node.set_description(caption.as_ref());
        });
        let heading = heading.on_hover_text(caption.as_ref());
        if reveal == Some(DocumentSection::Scene) {
            heading.scroll_to_me(Some(egui::Align::TOP));
        }
        ui.add(egui::Label::new(egui::RichText::new(attachment::summary(scene)).weak()).wrap());
        if scene.runtime_ui_mode() == RuntimeUiMode::Inherit
            && !scene.has_runtime_ui_override()
            && ui.button("Attach another UI document…").clicked()
        {
            return Some(PanelAction::AttachLocalUi);
        }
        if let Some(action) = pages::scene_startup(ui, scene, document) {
            return Some(action);
        }

        ui.separator();
        ui.strong("Canvas preview");
        inspector::preview_guides(
            ui,
            settings,
            self.settings.is_some(),
            &mut self.focus_guides,
        )
        .map(|configured| PanelAction::Preview(Some(configured)))
    }
}
