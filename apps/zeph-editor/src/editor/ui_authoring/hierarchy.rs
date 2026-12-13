use std::collections::BTreeMap;

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    Scene,
    editing::{EditSession, RuntimeUiEdit, SiblingPlacement},
};
use zeph_ui::{Document, Layer, Node, WidgetId};

use super::{
    Authoring, Editor, PanelAction, WidgetSelection, attached_document, inspector,
    panel::WidgetCreation, scene_startup_page,
};
use crate::editor::entities::{
    hierarchy_disclosure, hierarchy_indent, hierarchy_row_height, hierarchy_scroll,
    selectable_hierarchy_row,
};
use crate::editor::theme;
use crate::editor::workbench_inspector::inspector_button_width;

mod captions;
mod document;
pub(super) use document::{DocumentFocus, FocusRow};
mod icons;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::editor) enum HierarchyReveal {
    Unfiltered,
    Selection,
}

pub(in crate::editor) fn scene_hierarchy_heading(
    ui: &mut egui::Ui,
    title: &str,
    scene_id: &str,
    widgets: Option<&Widgets<'_>>,
) -> Option<PanelAction> {
    let caption = |ui: &mut egui::Ui| {
        ui.add(
            egui::Label::new(egui::RichText::new(title).strong())
                .halign(egui::Align::Min)
                .truncate(),
        )
        .on_hover_ui(|ui| {
            ui.strong(title);
            ui.weak(scene_id);
        });
    };
    let width = ui.available_width();
    let action = widgets.and_then(Widgets::document_action);
    if let Some(action) = action
        && width < inspector_button_width(ui, "Show UI Document")
    {
        let height = ui.text_style_height(&egui::TextStyle::Body);
        ui.allocate_ui_with_layout(
            egui::vec2(width.max(0.0), height),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let button = ui
                    .small_button("UI")
                    .on_hover_text("Show attached UI document");
                button.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        "Show attached UI document",
                    )
                });
                caption(ui);
                button.clicked().then_some(action)
            },
        )
        .inner
    } else {
        caption(ui);
        None
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    creation: WidgetCreation<'_>,
    selected: Option<WidgetId>,
    layer: Layer,
) -> Option<PanelAction> {
    let mut widgets = Widgets::new(creation, selected, layer);
    widgets.rebuild(ui, "");
    (0..widgets.len()).find_map(|index| widgets.show_row(ui, index, false))
}

pub(in crate::editor) fn for_authoring_scene<'a>(
    session: &'a EditSession,
    scene: &str,
    textures: &'a [AssetId],
    authoring: &'a Authoring,
    page: Option<Layer>,
    entity_selected: bool,
) -> Option<Widgets<'a>> {
    let mut widgets = for_scene(session, scene, textures, authoring.selection.as_ref(), page)?;
    widgets.document_tree = Some(document::Tree::new(
        &widgets.creation,
        page,
        entity_selected,
        authoring.document_focus.as_ref(),
    ));
    Some(widgets)
}

pub(in crate::editor) fn for_live_scene<'a>(
    session: &'a EditSession,
    scene: &str,
    textures: &'a [AssetId],
    live: &'a zeph_ui::Ui,
) -> Option<Widgets<'a>> {
    let (scene, id, _) = attached_document(session, scene)?;
    Some(Widgets::new(
        WidgetCreation {
            scene,
            document: live.document(),
            document_id: id,
            project: session.project(),
            textures,
        },
        None,
        live.layer(),
    ))
}

fn for_scene<'a>(
    session: &'a EditSession,
    scene: &str,
    textures: &'a [AssetId],
    selected: Option<&WidgetSelection>,
    page: Option<Layer>,
) -> Option<Widgets<'a>> {
    let (scene, id, document) = attached_document(session, scene)?;
    Some(Widgets::new(
        WidgetCreation {
            scene,
            document,
            document_id: id,
            project: session.project(),
            textures,
        },
        selected
            .filter(|selected| selected.document == *id)
            .map(|selected| selected.widget),
        page.unwrap_or_else(|| scene_startup_page(scene, document)),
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
            PanelAction::NavigateDocument(destination) => {
                self.navigate_ui_document(destination)?;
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
    creation: WidgetCreation<'a>,
    children: BTreeMap<Option<WidgetId>, Vec<&'a Node>>,
    rows: Vec<TreeRow<'a>>,
    document_tree: Option<document::Tree<'a>>,
    selected: Option<WidgetId>,
    layer: Layer,
    disclosure: egui::Id,
    filtered: bool,
    active: Option<usize>,
}

#[derive(Clone, Copy)]
struct TreeRow<'a> {
    kind: RowKind<'a>,
    depth: usize,
}

#[derive(Clone, Copy)]
enum RowKind<'a> {
    Document,
    Page(Layer),
    References,
    Scene(&'a Scene),
    Widget(&'a Node),
}

impl RowKind<'_> {
    fn id(self, base: egui::Id) -> egui::Id {
        match self {
            Self::Document => base.with("document"),
            Self::Page(layer) => base.with(("page", layer.as_str())),
            Self::References => base.with("references"),
            Self::Scene(scene) => base.with(("scene", &scene.id)),
            Self::Widget(node) => base.with(node.id),
        }
    }

    fn widget(self) -> Option<WidgetId> {
        match self {
            Self::Widget(node) => Some(node.id),
            _ => None,
        }
    }
}

impl<'a> Widgets<'a> {
    fn new(creation: WidgetCreation<'a>, selected: Option<WidgetId>, layer: Layer) -> Self {
        let mut children = BTreeMap::<_, Vec<_>>::new();
        for node in &creation.document.nodes {
            children.entry(node.parent).or_default().push(node);
        }
        Self {
            creation,
            children,
            rows: Vec::new(),
            document_tree: None,
            selected,
            layer,
            disclosure: egui::Id::NULL,
            filtered: false,
            active: None,
        }
    }

    fn disclosure_id(&self, ui: &egui::Ui) -> egui::Id {
        ui.make_persistent_id((
            "scene-widget-disclosure",
            &self.creation.scene.id,
            self.creation.document_id.as_str(),
        ))
    }

    pub fn rebuild(&mut self, ui: &egui::Ui, filter: &str) {
        self.disclosure = self.disclosure_id(ui);
        self.rows.clear();
        let filter = filter.trim().to_lowercase();
        self.filtered = !filter.is_empty();
        let mut search = document::SearchBuffer::default();
        if self.filtered {
            search.find_component_roots(&self.creation, &filter);
        }
        if self.document_tree.is_some() {
            self.rebuild_document(ui, &filter, &mut search);
        } else {
            append_page(
                &mut self.rows,
                &self.children,
                self.layer,
                0,
                if self.filtered {
                    WidgetFilter::Matches(&filter)
                } else {
                    WidgetFilter::Unfiltered
                },
                &|node| collapsed(ui, RowKind::Widget(node).id(self.disclosure), false),
                &mut search,
            );
        }
        self.active = self.find_active();
    }

    pub fn is_document_tree(&self) -> bool {
        self.document_tree.is_some()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn scroll_selection(&self) -> Option<(egui::Id, usize)> {
        let index = self.active?;
        let kind = self.rows[index].kind;
        if let Some(widget) = self.selected {
            if kind.widget() != Some(widget) {
                return None;
            }
        } else if let Some(tree) = &self.document_tree {
            let selected = match tree.focus {
                Some(focus) => focus.matches(kind),
                None => matches!(kind, RowKind::Page(page) if Some(page) == tree.active_page),
            };
            if !selected {
                return None;
            }
        }
        Some((kind.id(self.disclosure), index))
    }

    fn find_active(&self) -> Option<usize> {
        let selected = self.rows.iter().position(|row| {
            let widget = row.kind.widget();
            widget.is_some() && self.selected == widget
        });
        let Some(tree) = &self.document_tree else {
            return selected;
        };
        if tree.entity_selected {
            return None;
        }
        if selected.is_some() {
            return selected;
        }
        if let Some(focus) = tree.focus {
            if let Some(index) = self.rows.iter().position(|row| focus.matches(row.kind)) {
                return Some(index);
            }
            if let Some(index) = self
                .rows
                .iter()
                .position(|row| matches!(row.kind, RowKind::References))
            {
                return Some(index);
            }
        }
        tree.active_page
            .and_then(|page| {
                self.rows
                    .iter()
                    .position(|row| matches!(row.kind, RowKind::Page(layer) if layer == page))
                    .or_else(|| (!self.rows.is_empty()).then_some(0))
            })
            .or_else(|| (tree.focus.is_some() && !self.rows.is_empty()).then_some(0))
    }

    pub fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    pub fn reveal(&mut self, ui: &egui::Ui, filter: &str) -> bool {
        if !filter.trim().is_empty() {
            self.rebuild(ui, filter);
            if self.active_index().is_some_and(|index| {
                let kind = self.rows[index].kind;
                match self.selected {
                    Some(widget) => kind.widget() == Some(widget),
                    None => matches!(kind, RowKind::Page(layer) if layer == self.layer),
                }
            }) {
                return true;
            }
        }
        self.disclosure = self.disclosure_id(ui);
        let mut current = self.selected;
        while let Some(node) = current.and_then(|id| {
            self.creation
                .document
                .nodes
                .iter()
                .find(|node| node.id == id)
        }) {
            self.set_collapsed(ui, RowKind::Widget(node), false);
            current = node.parent;
        }
        if self.document_tree.is_some() {
            self.set_collapsed(ui, RowKind::Document, false);
            self.set_collapsed(ui, RowKind::Page(self.layer), false);
        }
        self.rebuild(ui, "");
        false
    }

    pub fn selection(&self, ui: &egui::Ui, index: usize, activate: bool) -> Option<PanelAction> {
        let row = self.rows.get(index)?.kind;
        if self.is_document_tree() {
            return self.select_document_row(ui, row, activate);
        }
        row.widget().map(PanelAction::Select)
    }

    pub fn set_all_collapsed(&self, ui: &egui::Ui, collapsed: bool) {
        if self.is_document_tree() {
            self.set_collapsed(ui, RowKind::Document, collapsed);
            self.set_collapsed(ui, RowKind::References, collapsed);
            for layer in Layer::BUILTIN
                .into_iter()
                .chain(self.creation.document.named_pages())
            {
                self.set_collapsed(ui, RowKind::Page(layer), collapsed);
            }
        }
        ui.data_mut(|data| {
            for id in self.children.keys().flatten() {
                data.insert_temp(self.disclosure.with(id), collapsed);
            }
        });
    }

    pub fn add_menu(&self, ui: &mut egui::Ui) -> Option<PanelAction> {
        let menu = ui.menu_button("Add UI", |ui| self.add_choices(ui));
        menu.response
            .on_hover_text("Add a control to the current UI page");
        menu.inner.flatten()
    }

    pub fn document_action(&self) -> Option<PanelAction> {
        self.is_document_tree()
            .then_some(PanelAction::NavigateDocument(
                super::navigation::Destination::Document,
            ))
    }

    pub fn add_choices(&self, ui: &mut egui::Ui) -> Option<PanelAction> {
        let current = self
            .creation
            .document
            .nodes
            .iter()
            .find(|node| self.selected == Some(node.id));
        self.creation.choices_for(ui, self.layer, current)
    }

    pub fn root_choices(&self, ui: &mut egui::Ui) -> Option<PanelAction> {
        self.creation.choices_for(ui, self.layer, None)
    }

    pub fn navigate_branch(&self, ui: &egui::Ui, index: usize, right: bool) -> Option<usize> {
        let row = self.rows[index];
        let collapsed = self.is_collapsed(ui, row.kind);
        if !self.filtered && self.has_children(row.kind) && collapsed == right {
            self.set_collapsed(ui, row.kind, !collapsed);
            ui.ctx().request_repaint();
            return None;
        }
        if right {
            self.rows
                .get(index + 1)
                .filter(|child| child.depth > row.depth)?;
            Some(index + 1)
        } else {
            self.rows[..index]
                .iter()
                .rposition(|candidate| candidate.depth < row.depth)
        }
    }

    pub fn show_row(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        tree_focus: bool,
    ) -> Option<PanelAction> {
        let row = self.rows[index];
        let RowKind::Widget(node) = row.kind else {
            return self.show_document_row(ui, row, tree_focus);
        };
        self.show_widget_row(ui, row, node)
    }

    pub(in crate::editor) fn show_document_only(
        &mut self,
        ui: &mut egui::Ui,
        reveal: Option<HierarchyReveal>,
    ) -> Option<PanelAction> {
        if reveal.is_some() {
            self.reveal(ui, "");
        } else {
            self.rebuild(ui, "");
        }
        let height = hierarchy_row_height(ui);
        let scroll_id = egui::IdSalt::new("demo-ui-tree");
        let scroll = hierarchy_scroll(
            ui,
            scroll_id,
            self.len(),
            self.scroll_selection(),
            reveal.and(self.active_index()),
            false,
        );
        scroll
            .show_rows(ui, height, self.len(), |ui, visible| {
                let mut action = None;
                for index in visible {
                    action = self.show_row(ui, index, false).or(action);
                }
                action
            })
            .inner
    }

    fn show_widget_row(
        &self,
        ui: &mut egui::Ui,
        row: TreeRow<'a>,
        node: &Node,
    ) -> Option<PanelAction> {
        let label = inspector::widget_name(node);
        let selected = self.selected == Some(node.id)
            && self
                .document_tree
                .as_ref()
                .is_none_or(|tree| !tree.entity_selected);
        let disclosure = row.kind.id(self.disclosure);
        let linked = self
            .creation
            .project
            .linked_ui_widget(self.creation.document_id, node.id);
        let source = self
            .creation
            .project
            .ui_component_source(self.creation.document_id, node.id);
        let provenance = match (linked, source) {
            (Some(link), _) if link.overridden => {
                format!("Override linked component {}", link.name)
            }
            (Some(link), _) => format!("Inherited linked component {}", link.name),
            (_, Some(name)) => format!("Shared component source {name}"),
            _ => inspector::widget_kind(node).to_owned(),
        };
        let response = ui
            .push_id(disclosure, |ui| {
                ui.horizontal(|ui| {
                    let height = hierarchy_row_height(ui);
                    let collapsed = self.is_collapsed(ui, row.kind);
                    let branches = self.has_children(row.kind) && !self.filtered;
                    let compact_leaf = !branches
                        && ui
                            .available_rect_before_wrap()
                            .intersect(ui.clip_rect())
                            .width()
                            < 86.0;
                    let toggle = if compact_leaf {
                        if row.depth > 0 {
                            ui.add_space(4.0 + row.depth.min(6) as f32);
                        }
                        false
                    } else {
                        hierarchy_indent(ui, row.depth, 0.0);
                        hierarchy_disclosure(ui, height, branches.then_some(collapsed))
                    };
                    let response = selectable_hierarchy_row(
                        ui,
                        height,
                        label,
                        |ui, galley| {
                            captions::compact(ui, &self.children[&node.parent], node, galley)
                        },
                        selected,
                        egui::Sense::click_and_drag(),
                        |ui, center| {
                            if compact_leaf && row.depth > 0 {
                                icons::branch_guide(ui, center);
                            }
                            icons::paint(ui, center, node);
                            if linked.is_some() || source.is_some() {
                                icons::component_badge(ui, center, linked.is_some());
                            }
                        },
                    );
                    if toggle || branches && response.double_clicked() {
                        self.set_collapsed(ui, row.kind, !collapsed);
                        ui.ctx().request_repaint();
                    }
                    response
                })
                .inner
            })
            .inner
            .on_hover_ui(|ui| {
                ui.set_max_width(ui.spacing().tooltip_width);
                if !node.text.is_empty() && label != provenance {
                    ui.add(egui::Label::new(egui::RichText::new(label).strong()).wrap());
                }
                ui.label(&provenance);
            });
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                response.enabled(),
                selected,
                format!("{label} ({provenance})"),
            )
        });
        if linked.is_some_and(|link| link.root != node.id) {
            return self
                .creation
                .context_menu(&response, self.widget_page(node), Some(node))
                .or_else(|| self.select_widget_row(ui, row.kind, &response));
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            response.dnd_set_drag_payload(WidgetSelection {
                document: self.creation.document_id.clone(),
                widget: node.id,
            });
        }
        self.creation
            .context_menu(&response, self.widget_page(node), Some(node))
            .or_else(|| {
                reorder_drop(
                    ui,
                    &response,
                    self.creation.document_id,
                    self.creation.document,
                    node,
                )
                .map(PanelAction::Edit)
            })
            .or_else(|| self.select_widget_row(ui, row.kind, &response))
    }

    fn select_widget_row(
        &self,
        ui: &egui::Ui,
        kind: RowKind<'a>,
        response: &egui::Response,
    ) -> Option<PanelAction> {
        if response.clicked() {
            if self.is_document_tree() {
                self.select_document_row(ui, kind, true)
            } else {
                kind.widget().map(PanelAction::Select)
            }
        } else {
            None
        }
    }

    fn widget_page(&self, node: &Node) -> Layer {
        if self.is_document_tree() {
            super::effective_layer(self.creation.document, node)
        } else {
            self.layer
        }
    }

    fn has_children(&self, row: RowKind<'a>) -> bool {
        match row {
            RowKind::Document | RowKind::References => true,
            RowKind::Page(page) => self.roots(page).next().is_some(),
            RowKind::Widget(node) => self.children.contains_key(&Some(node.id)),
            RowKind::Scene(_) => false,
        }
    }

    fn roots(&self, page: Layer) -> impl Iterator<Item = &'a Node> + '_ {
        self.children
            .get(&None)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |node| node.layer.unwrap_or_default() == page)
    }

    fn is_collapsed(&self, ui: &egui::Ui, row: RowKind<'a>) -> bool {
        let default = match row {
            RowKind::Document => self
                .document_tree
                .as_ref()
                .is_some_and(|tree| tree.active_page.is_none()),
            RowKind::Page(page) => self
                .document_tree
                .as_ref()
                .is_none_or(|tree| tree.active_page != Some(page)),
            RowKind::References => true,
            _ => false,
        };
        collapsed(ui, row.id(self.disclosure), default)
    }

    fn set_collapsed(&self, ui: &egui::Ui, row: RowKind<'a>, collapsed: bool) {
        ui.data_mut(|data| data.insert_temp(row.id(self.disclosure), collapsed));
    }
}

fn collapsed(ui: &egui::Ui, key: egui::Id, default: bool) -> bool {
    ui.data(|data| data.get_temp(key)).unwrap_or(default)
}

#[derive(Clone, Copy)]
enum WidgetFilter<'a> {
    Unfiltered,
    Matches(&'a str),
    MatchingPage,
    ComponentBranch,
}

fn append_page<'a>(
    rows: &mut Vec<TreeRow<'a>>,
    children: &BTreeMap<Option<WidgetId>, Vec<&'a Node>>,
    page: Layer,
    depth: usize,
    filter: WidgetFilter<'_>,
    collapsed: &impl Fn(&Node) -> bool,
    search: &mut document::SearchBuffer,
) {
    for root in children
        .get(&None)
        .into_iter()
        .flatten()
        .filter(|node| node.layer.unwrap_or_default() == page)
    {
        append_rows(rows, root, depth, children, filter, collapsed, search);
    }
}

fn append_rows<'a>(
    rows: &mut Vec<TreeRow<'a>>,
    node: &'a Node,
    depth: usize,
    children: &BTreeMap<Option<WidgetId>, Vec<&'a Node>>,
    filter: WidgetFilter<'_>,
    is_collapsed: &impl Fn(&Node) -> bool,
    search: &mut document::SearchBuffer,
) {
    let filter = match filter {
        WidgetFilter::Matches(_) | WidgetFilter::MatchingPage
            if search.matches_component_root(node.id) =>
        {
            WidgetFilter::ComponentBranch
        }
        filter => filter,
    };
    let start = rows.len();
    rows.push(TreeRow {
        kind: RowKind::Widget(node),
        depth,
    });
    let collapsed = matches!(
        filter,
        WidgetFilter::Unfiltered | WidgetFilter::MatchingPage
    ) && is_collapsed(node);
    if !collapsed
        || matches!(filter, WidgetFilter::MatchingPage) && search.on_component_path(node.id)
    {
        for child in children.get(&Some(node.id)).into_iter().flatten() {
            if !collapsed || search.on_component_path(child.id) {
                append_rows(
                    rows,
                    child,
                    depth + 1,
                    children,
                    filter,
                    is_collapsed,
                    search,
                );
            }
        }
    }
    if let WidgetFilter::Matches(filter) = filter
        && rows.len() == start + 1
        && !search.contains(inspector::widget_name(node), filter)
        && !search.contains(inspector::widget_kind(node), filter)
        && !search.contains_id(node.id, filter)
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
