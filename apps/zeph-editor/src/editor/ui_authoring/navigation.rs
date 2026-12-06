use anyhow::{Context, Result};
use zeph_render::{RuntimeUiMode, editing::EditCommand};
use zeph_ui::Layer;

use super::document_settings::DocumentSection;
use super::hierarchy::{DocumentFocus, FocusRow, HierarchyReveal};
use super::{
    Editor, PreviewSettings, SET_SCENE_RUNTIME_UI_MODE, attached_document, scene_startup_page,
};

pub(in crate::editor) enum Destination {
    Document,
    Page(Layer),
    Browse(Option<String>),
    Context,
    Shared(String),
    Reference(String),
    Inherit,
}

impl Editor {
    pub(in crate::editor) fn take_ui_page_reveal(&mut self) -> Option<HierarchyReveal> {
        self.ui_authoring.reveal_hierarchy_page.take()
    }

    pub(super) fn navigate_ui_document(&mut self, destination: Destination) -> Result<()> {
        self.ensure_scene_navigation()?;
        let reveal_in_hierarchy = !matches!(destination, Destination::Page(_));
        let mut page = self.hierarchy_ui_page();
        let mut section = None;
        match destination {
            Destination::Document => {
                self.select_ui_widget(None)?;
                section = Some(DocumentSection::Document);
            }
            Destination::Page(layer) => {
                self.select_ui_widget(None)?;
                page = Some(layer);
            }
            Destination::Browse(scene) => {
                self.entities.clear_selection();
                self.select_ui_widget(None)?;
                self.focus_ui_document_row(scene.map_or(FocusRow::References, FocusRow::Scene));
                return Ok(());
            }
            Destination::Context => {
                self.select_ui_widget(None)?;
                section = Some(DocumentSection::Scene);
            }
            Destination::Shared(scene) => {
                if scene != self.selected {
                    self.activate_scene_tab(scene)?;
                }
                self.select_ui_widget(None)?;
                section = Some(DocumentSection::Document);
            }
            Destination::Reference(scene) => self.activate_scene_tab(scene)?,
            Destination::Inherit => {
                return self.invoke_action(
                    SET_SCENE_RUNTIME_UI_MODE,
                    Some(EditCommand::SetSceneRuntimeUiMode {
                        scene: self.selected.clone(),
                        mode: RuntimeUiMode::Inherit,
                    }),
                );
            }
        }
        let (scene, _, document) = attached_document(&self.session, &self.selected)
            .context("This scene has no UI document")?;
        let layer = page
            .filter(|&layer| document.has_layer(layer))
            .unwrap_or_else(|| scene_startup_page(scene, document));
        self.entities.clear_selection();
        self.set_ui_preview(Some(PreviewSettings {
            layer,
            ..self.ui_authoring.settings.unwrap_or_default()
        }))?;
        if section.is_some() {
            self.focus_ui_document_row(FocusRow::Document);
        } else {
            self.ui_authoring.document_focus = None;
        }
        if let Some(draft) = &mut self.ui_authoring.creation {
            draft.visible = false;
        }
        self.ui_authoring.reveal_hierarchy_page =
            reveal_in_hierarchy.then_some(HierarchyReveal::Unfiltered);
        self.ui_authoring.reveal_document_section = section;
        Ok(())
    }

    fn focus_ui_document_row(&mut self, row: FocusRow) {
        self.ui_authoring.document_focus =
            attached_document(&self.session, &self.selected).map(|(scene, document, _)| {
                DocumentFocus {
                    scene: scene.id.clone(),
                    document: document.clone(),
                    row,
                }
            });
    }
}
