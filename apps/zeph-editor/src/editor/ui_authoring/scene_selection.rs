use anyhow::{Result, ensure};
use zeph_asset::AssetId;
use zeph_render::editing::EditSession;
use zeph_ui::{Document, Layer, Node, WidgetId};

use super::{
    Authoring, Draft, Editor, HierarchyReveal, PreviewSettings, WidgetSelection, attached_document,
    effective_layer, hierarchy::DocumentFocus, scene_startup_page,
};

pub(super) struct SceneSelection {
    document: AssetId,
    layer: Layer,
    widget: Option<WidgetId>,
    focus: Option<DocumentFocus>,
    properties: bool,
}

impl Authoring {
    pub(super) fn clear_selection(&mut self) {
        self.selection = None;
        self.document_focus = None;
        self.draft = None;
        self.script_name = Default::default();
        self.show_widget_properties = false;
        self.focus_text = false;
        self.page_selected = false;
    }

    pub(super) fn retain_page_selection(&mut self, document: &Document, layer: Layer) {
        if self.selection.as_ref().is_some_and(|selection| {
            document
                .nodes
                .iter()
                .find(|node| node.id == selection.widget)
                .is_some_and(|node| effective_layer(document, node) != layer)
        }) {
            self.clear_selection();
        }
    }

    pub(super) fn select(&mut self, document: &AssetId, node: Option<&Node>) {
        self.focus_text = false;
        let selection = node.map(|node| WidgetSelection {
            document: document.clone(),
            widget: node.id,
        });
        if selection != self.selection {
            self.script_name = Default::default();
        }
        self.selection = selection;
        self.show_widget_properties &= node.is_some();
        self.draft = node.map(|node| Draft {
            original: node.clone(),
            value: node.clone(),
            active_input: None,
            named_action: None,
            action_list: None,
            error: None,
        });
    }

    pub(super) fn synchronize_selection(&mut self, current: Option<(&AssetId, &Document)>) {
        let Some((id, document)) = current else {
            self.clear_selection();
            return;
        };
        let selected = self
            .selection
            .as_ref()
            .filter(|selection| &selection.document == id)
            .and_then(|selection| {
                document
                    .nodes
                    .iter()
                    .find(|node| node.id == selection.widget)
            });
        let current = match (selected, self.draft.as_ref()) {
            (Some(node), Some(draft)) => node.same_authored_values(&draft.original),
            (None, None) => true,
            _ => false,
        };
        if !current {
            self.select(id, selected);
        }
    }

    pub(in crate::editor) fn ensure_widget_input_finished(&self) -> Result<()> {
        ensure!(
            !self.draft.as_ref().is_some_and(Draft::dirty)
                && !self.script_name.has_uncommitted_text(),
            "Finish or cancel the current UI widget edit before switching scenes"
        );
        Ok(())
    }

    pub(in crate::editor) fn reconcile_scene_selections(&mut self, session: &EditSession) {
        self.scene_selections.retain(|scene, saved| {
            let Some((_, id, document)) = attached_document(session, scene) else {
                return false;
            };
            if saved.document != *id || !document.has_layer(saved.layer) {
                return false;
            }
            // A deleted widget's numeric ID can be reused before the tab is revisited.
            saved.widget = saved.widget.filter(|&widget| {
                document
                    .nodes
                    .iter()
                    .any(|node| node.id == widget && effective_layer(document, node) == saved.layer)
            });
            true
        });
    }

    pub(in crate::editor) fn forget_scene(&mut self, scene: &str) {
        self.scene_selections.remove(scene);
    }
}

impl Editor {
    pub(in crate::editor) fn remember_scene_ui(&mut self) {
        let state = &self.ui_authoring;
        if self.entities.selected().is_some()
            || (state.selection.is_none() && state.document_focus.is_none() && !state.page_selected)
        {
            return;
        }
        let Some(layer) = self.hierarchy_ui_page() else {
            return;
        };
        let Some((_, id, _)) = attached_document(&self.session, &self.selected) else {
            return;
        };
        let state = &mut self.ui_authoring;
        state.scene_selections.insert(
            self.selected.clone(),
            SceneSelection {
                document: id.clone(),
                layer,
                widget: state.selection.as_ref().map(|selected| selected.widget),
                focus: state.document_focus.take(),
                properties: state.show_widget_properties,
            },
        );
    }

    pub(in crate::editor) fn restore_scene_ui(&mut self) {
        let state = &mut self.ui_authoring;
        let saved = state.scene_selections.remove(&self.selected);
        state.clear_selection();
        state.reveal_hierarchy_page = None;
        state.reveal_document_section = None;
        let Some((scene, id, document)) = attached_document(&self.session, &self.selected) else {
            return;
        };
        let mut layer = scene_startup_page(scene, document);
        if let Some(saved) = saved.filter(|s| s.document == *id && document.has_layer(s.layer)) {
            layer = saved.layer;
            state.document_focus = saved.focus;
            state.page_selected = true;
            if let Some(node) = saved
                .widget
                .and_then(|widget| document.nodes.iter().find(|node| node.id == widget))
                .filter(|node| effective_layer(document, node) == layer)
            {
                state.select(id, Some(node));
                state.show_widget_properties = saved.properties;
                self.entities.clear_selection();
            }
            if self.entities.selected().is_none() {
                state.reveal_hierarchy_page = Some(HierarchyReveal::Selection);
            }
        }
        if let Some(settings) = state.settings {
            self.change_ui_preview(Some(PreviewSettings { layer, ..settings }));
        }
    }
}
