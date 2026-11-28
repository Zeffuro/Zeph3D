use std::collections::BTreeMap;

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::editing::{EditSession, RuntimeUiEdit, SiblingPlacement};
use zeph_render::{Project, Scene};
use zeph_ui::{Document, Layer, Node, WidgetId};

use super::{
    Editor, PanelAction, WidgetSelection, attached_document, inspector, panel::WidgetCreation,
    scene_startup_page,
};
use crate::editor::entities::{
    hierarchy_disclosure, hierarchy_indent, hierarchy_row_height, selectable_hierarchy_row,
};
use crate::editor::theme;

mod icons;
#[cfg(test)]
mod tests;

pub(super) fn show(
    ui: &mut egui::Ui,
    document_id: &AssetId,
    document: &Document,
    selected: Option<WidgetId>,
    layer: Layer,
    scene: &Scene,
    textures: &[AssetId],
    project: &Project,
) -> Option<PanelAction> {
    let mut widgets = Widgets::new(
        document_id,
        document,
        selected,
        layer,
        scene,
        textures,
        project,
    );
    widgets.rebuild(ui, "");
    (0..widgets.len()).find_map(|index| widgets.show_row(ui, index))
}

pub(in crate::editor) fn for_scene<'a>(
    session: &'a EditSession,
    scene: &str,
    textures: &'a [AssetId],
    selected: Option<&WidgetSelection>,
    page: Option<Layer>,
) -> Option<Widgets<'a>> {
    let (scene, id, document) = attached_document(session, scene)?;
    Some(Widgets::new(
        id,
        document,
        selected
            .filter(|selected| selected.document == *id)
            .map(|selected| selected.widget),
        page.unwrap_or_else(|| scene_startup_page(scene, document)),
        scene,
        textures,
        session.project(),
    ))
}

impl Editor {
    pub(in crate::editor) fn apply_widget_hierarchy_action(
        &mut self,
        ctx: &egui::Context,
        action: PanelAction,
    ) -> anyhow::Result<()> {
        if !self.finish_ui_widget_input(ctx) {
            return Ok(());
        }
        let (_, document, _) = attached_document(&self.session, &self.selected)
            .ok_or_else(|| anyhow::anyhow!("This scene has no Runtime UI"))?;
        match action {
            PanelAction::Select(widget) => self.select_ui_widget(Some(WidgetSelection {
                document: document.clone(),
                widget,
            }))?,
            PanelAction::Edit(operation) => {
                self.apply_ui_panel_edit(document.clone(), operation)?
            }
            PanelAction::CopyWidgetBranch(widget) => {
                return self.copy_widget_branch_to_clipboard(ctx, document.clone(), widget);
            }
            PanelAction::PasteWidgetBranch { page, parent } => {
                self.request_widget_paste(ctx, document.clone(), page, parent);
                return Ok(());
            }
            _ => unreachable!("hierarchy actions select or edit a widget"),
        }
        Self::request_ui_inspector(ctx);
        Ok(())
    }

    pub(in crate::editor) fn widget_paste_destination(
        &self,
    ) -> Option<(AssetId, Layer, Option<WidgetId>)> {
        let selection = self
            .selected_ui_widget()
            .filter(|_| self.entities.selected().is_none());
        if !self.ui_design_active() && selection.is_none() {
            return None;
        }
        let (scene, id, document) = attached_document(&self.session, &self.selected)?;
        let selected = selection
            .filter(|selection| selection.document == *id)
            .and_then(|selection| {
                document
                    .nodes
                    .iter()
                    .find(|node| node.id == selection.widget)
            });
        let page = self
            .hierarchy_ui_page()
            .unwrap_or_else(|| scene_startup_page(scene, document));
        let (page, parent, _) = WidgetCreation {
            scene,
            document,
            document_id: id,
            project: self.session.project(),
            textures: &[],
        }
        .placement(page, selected);
        Some((id.clone(), page, parent))
    }
}

pub(in crate::editor) struct Widgets<'a> {
    document_id: &'a AssetId,
    creation: WidgetCreation<'a>,
    children: BTreeMap<Option<WidgetId>, Vec<&'a Node>>,
    rows: Vec<WidgetRow<'a>>,
    selected: Option<WidgetId>,
    layer: Layer,
    disclosure: egui::Id,
    filtered: bool,
}

#[derive(Clone, Copy)]
struct WidgetRow<'a> {
    node: &'a Node,
    depth: usize,
}

impl<'a> Widgets<'a> {
    fn new(
        document_id: &'a AssetId,
        document: &'a Document,
        selected: Option<WidgetId>,
        layer: Layer,
        scene: &'a Scene,
        textures: &'a [AssetId],
        project: &'a Project,
    ) -> Self {
        let mut children = BTreeMap::<_, Vec<_>>::new();
        for node in &document.nodes {
            if node.parent.is_some() || node.layer.unwrap_or_default() == layer {
                children.entry(node.parent).or_default().push(node);
            }
        }
        Self {
            document_id,
            creation: WidgetCreation {
                scene,
                document,
                document_id,
                project,
                textures,
            },
            children,
            rows: Vec::new(),
            selected,
            layer,
            disclosure: egui::Id::NULL,
            filtered: false,
        }
    }

    pub fn rebuild(&mut self, ui: &egui::Ui, filter: &str) {
        self.disclosure = ui.make_persistent_id((
            "scene-widget-disclosure",
            &self.creation.scene.id,
            self.document_id.as_str(),
        ));
        self.rows.clear();
        let filter = filter.trim().to_lowercase();
        self.filtered = !filter.is_empty();
        let disclosure = self.disclosure;
        let append = |rows: &mut Vec<_>, root| {
            append_rows(rows, root, 0, &self.children, &filter, &|id| {
                ui.data(|data| data.get_temp(disclosure.with(id)))
                    .unwrap_or(false)
            });
        };
        for root in self.children.get(&None).into_iter().flatten() {
            append(&mut self.rows, root);
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| self.selected == Some(row.node.id))
    }

    pub fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    pub fn reveal(&mut self, ui: &egui::Ui) {
        let mut current = self.selected;
        while let Some(node) = current.and_then(|id| {
            self.creation
                .document
                .nodes
                .iter()
                .find(|node| node.id == id)
        }) {
            self.set_collapsed(ui, node.id, false);
            current = node.parent;
        }
        self.rebuild(ui, "");
    }

    pub fn selection(&self, index: usize) -> PanelAction {
        PanelAction::Select(self.rows[index].node.id)
    }

    pub fn set_all_collapsed(&self, ui: &egui::Ui, collapsed: bool) {
        ui.data_mut(|data| {
            for id in self.children.keys().flatten() {
                data.insert_temp(self.disclosure.with(id), collapsed);
            }
        });
    }

    pub fn add_menu(&self, ui: &mut egui::Ui) -> Option<PanelAction> {
        let current = self
            .creation
            .document
            .nodes
            .iter()
            .find(|node| self.selected == Some(node.id));
        let menu = ui.menu_button("Add UI", |ui| {
            self.creation.choices_for(ui, self.layer, current)
        });
        menu.response
            .on_hover_text("Add a control to the current UI page");
        menu.inner.flatten()
    }

    pub fn root_choices(&self, ui: &mut egui::Ui) -> Option<PanelAction> {
        self.creation.choices_for(ui, self.layer, None)
    }

    pub fn navigate_branch(&self, ui: &egui::Ui, index: usize, right: bool) -> Option<usize> {
        let row = self.rows[index];
        let id = row.node.id;
        let collapsed = self.is_collapsed(ui, id);
        if !self.filtered && self.children.contains_key(&Some(id)) && collapsed == right {
            self.set_collapsed(ui, id, !collapsed);
            ui.ctx().request_repaint();
            return None;
        }
        if right {
            self.rows
                .get(index + 1)
                .filter(|child| child.depth > row.depth)?;
            Some(index + 1)
        } else {
            let parent = row.node.parent?;
            self.rows[..index]
                .iter()
                .rposition(|candidate| candidate.node.id == parent)
        }
    }

    pub fn show_row(&self, ui: &mut egui::Ui, index: usize) -> Option<PanelAction> {
        let row = self.rows[index];
        let node = row.node;
        let label = inspector::widget_name(node);
        let selected = self.selected == Some(node.id);
        let disclosure = self.disclosure.with(node.id);
        let linked = self
            .creation
            .project
            .linked_ui_component(self.document_id, node.id);
        let source = self
            .creation
            .project
            .ui_component_source(self.document_id, node.id);
        let response = ui
            .push_id(disclosure, |ui| {
                ui.horizontal(|ui| {
                    let height = hierarchy_row_height(ui);
                    hierarchy_indent(ui, row.depth, 0.0);
                    let collapsed = self.is_collapsed(ui, node.id);
                    let branches = self.children.contains_key(&Some(node.id)) && !self.filtered;
                    let toggle = hierarchy_disclosure(ui, height, branches.then_some(collapsed));
                    let response = selectable_hierarchy_row(
                        ui,
                        height,
                        label,
                        selected,
                        egui::Sense::click_and_drag(),
                        |ui, center| icons::paint(ui, center, node),
                    );
                    if toggle || branches && response.double_clicked() {
                        self.set_collapsed(ui, node.id, !collapsed);
                        ui.ctx().request_repaint();
                    }
                    response
                })
                .inner
            })
            .inner
            .on_hover_text(match (linked, source) {
                (Some((name, _)), _) => {
                    format!("{} / Linked component {name}", inspector::widget_kind(node))
                }
                (_, Some(name)) => {
                    format!("{} / Component source {name}", inspector::widget_kind(node))
                }
                _ => inspector::widget_kind(node).to_owned(),
            });
        if linked.is_some_and(|(_, root)| root != node.id) {
            return self
                .creation
                .context_menu(&response, self.layer, Some(node))
                .or_else(|| response.clicked().then_some(PanelAction::Select(node.id)));
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            response.dnd_set_drag_payload(WidgetSelection {
                document: self.document_id.clone(),
                widget: node.id,
            });
        }
        self.creation
            .context_menu(&response, self.layer, Some(node))
            .or_else(|| {
                reorder_drop(
                    ui,
                    &response,
                    self.document_id,
                    self.creation.document,
                    node,
                )
                .map(PanelAction::Edit)
            })
            .or_else(|| response.clicked().then_some(PanelAction::Select(node.id)))
    }

    fn is_collapsed(&self, ui: &egui::Ui, widget: WidgetId) -> bool {
        ui.data(|data| data.get_temp(self.disclosure.with(widget)))
            .unwrap_or(false)
    }

    fn set_collapsed(&self, ui: &egui::Ui, widget: WidgetId, collapsed: bool) {
        ui.data_mut(|data| data.insert_temp(self.disclosure.with(widget), collapsed));
    }
}

fn append_rows<'a>(
    rows: &mut Vec<WidgetRow<'a>>,
    node: &'a Node,
    depth: usize,
    children: &BTreeMap<Option<WidgetId>, Vec<&'a Node>>,
    filter: &str,
    collapsed: &impl Fn(WidgetId) -> bool,
) {
    let start = rows.len();
    rows.push(WidgetRow { node, depth });
    if !filter.is_empty() || !collapsed(node.id) {
        for child in children.get(&Some(node.id)).into_iter().flatten() {
            append_rows(rows, child, depth + 1, children, filter, collapsed);
        }
    }
    if !filter.is_empty()
        && rows.len() == start + 1
        && !inspector::widget_name(node).to_lowercase().contains(filter)
        && !inspector::widget_kind(node).to_lowercase().contains(filter)
        && !node.id.to_string().contains(filter)
    {
        rows.pop();
    }
}

fn reorder_drop(
    ui: &egui::Ui,
    response: &egui::Response,
    document_id: &AssetId,
    document: &Document,
    target: &Node,
) -> Option<RuntimeUiEdit> {
    if !response.enabled() {
        return None;
    }
    let payload = response.dnd_hover_payload::<WidgetSelection>()?;
    if payload.document != *document_id || payload.widget == target.id {
        return None;
    }
    let source = document
        .nodes
        .iter()
        .find(|node| node.id == payload.widget)?;
    if !source.shares_container(target) {
        return None;
    }
    let rect = response.rect;
    let after = ui.ctx().pointer_hover_pos()?.y >= rect.center().y;
    let edge = if after { rect.bottom() } else { rect.top() };
    ui.painter().hline(
        rect.x_range(),
        edge,
        egui::Stroke::new(2.0, theme::accent(ui)),
    );
    response.dnd_release_payload::<WidgetSelection>()?;
    Some(RuntimeUiEdit::ReorderWidget {
        widget: source.id,
        sibling: target.id,
        placement: if after {
            SiblingPlacement::After
        } else {
            SiblingPlacement::Before
        },
    })
}
