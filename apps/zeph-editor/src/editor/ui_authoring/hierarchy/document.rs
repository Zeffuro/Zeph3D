use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{RuntimeUiMode, Scene};
use zeph_ui::{Document, Layer, WidgetId};

use super::{RowKind, TreeRow, WidgetFilter, Widgets, append_page, collapsed, icons};
use crate::editor::{
    entities::{
        hierarchy_disclosure, hierarchy_indent, hierarchy_row_height, hierarchy_row_menu,
        selectable_hierarchy_row,
    },
    scene_browser::{scene_caption, scene_title_collides},
    ui_authoring::{
        PanelAction, attachment, inspector::layer_label, navigation::Destination,
        panel::WidgetCreation,
    },
    workbench_inspector::inspector_button_width,
};

pub(in crate::editor::ui_authoring) struct DocumentFocus {
    pub scene: String,
    pub document: AssetId,
    pub row: FocusRow,
}

pub(in crate::editor::ui_authoring) enum FocusRow {
    Document,
    References,
    Scene(String),
}

impl FocusRow {
    pub(super) fn matches(&self, kind: RowKind<'_>) -> bool {
        match (self, kind) {
            (Self::Document, RowKind::Document) | (Self::References, RowKind::References) => true,
            (Self::Scene(id), RowKind::Scene(scene)) => *id == scene.id,
            _ => false,
        }
    }
}

pub(super) struct Tree<'a> {
    references: Vec<&'a Scene>,
    shared_scene: Option<&'a str>,
    binding: Option<&'static str>,
    shared: bool,
    can_revert: bool,
    pub(super) active_page: Option<Layer>,
    pub(super) entity_selected: bool,
    pub(super) focus: Option<&'a FocusRow>,
}

fn document_scope_badge(ui: &egui::Ui, label: &str, room: f32) -> Option<(egui::WidgetText, f32)> {
    let text = egui::WidgetText::from(egui::RichText::new(label).small().strong()).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Small,
    );
    let width = text.size().x.ceil() + ui.spacing().item_spacing.x;
    (width <= room).then(|| (text.into(), width))
}

#[cfg(test)]
#[test]
fn document_scope_badge_reserves_only_the_width_it_can_fit() {
    let context = egui::Context::default();
    let _ = context.run_ui(egui::RawInput::default(), |ui| {
        let expanded = "Szenenuebergreifend gemeinsam verwendet";
        assert!(document_scope_badge(ui, "Shared", 70.0).is_some());
        assert!(document_scope_badge(ui, expanded, 70.0).is_none());
        let (_, width) = document_scope_badge(ui, expanded, 255.0).unwrap();
        assert!(width > 70.0);
    });
}

impl<'a> Tree<'a> {
    pub(super) fn new(
        creation: &WidgetCreation<'a>,
        active_page: Option<Layer>,
        entity_selected: bool,
        focus: Option<&'a DocumentFocus>,
    ) -> Self {
        let project = creation.project;
        let id = creation.document_id;
        let scene = creation.scene;
        let references = attachment::document_scenes(project, id).collect::<Vec<_>>();
        let default = project.default_runtime_ui_id();
        let shared = attachment::document_is_shared(project, id, references.len());
        let shared_scene = if shared {
            Some(scene.id.as_str())
        } else {
            project.scenes.iter().find_map(|candidate| {
                (candidate.runtime_ui_id().is_some() && candidate.runtime_ui_id() == default)
                    .then_some(candidate.id.as_str())
            })
        };
        let can_revert = scene.runtime_ui_mode() == RuntimeUiMode::Override && default.is_some();
        let binding = if scene.runtime_ui_mode() == RuntimeUiMode::Inherit {
            Some("Inherited")
        } else if can_revert {
            Some("Override")
        } else {
            None
        };
        Self {
            references,
            shared_scene,
            binding,
            shared,
            can_revert,
            active_page,
            entity_selected,
            focus: focus
                .filter(|focus| focus.scene == scene.id && focus.document == *id)
                .map(|focus| &focus.row),
        }
    }

    fn actions(&self, ui: &mut egui::Ui, focus_first: bool) -> Option<PanelAction> {
        let shared_action = if self.shared {
            "Open shared document"
        } else {
            "Open project default UI"
        };
        let shared = self.shared_scene.and_then(|scene| {
            let button = ui.button(shared_action);
            if focus_first {
                button.request_focus();
            }
            button
                .clicked()
                .then(|| Destination::Shared(scene.to_owned()))
        });
        let destination =
            shared.or_else(|| {
                let context = ui
                    .button("Edit in context")
                    .on_hover_text("Show the UI settings for this scene.");
                if focus_first && self.shared_scene.is_none() {
                    context.request_focus();
                }
                if context.clicked() {
                    Some(Destination::Context)
                } else {
                    (self.can_revert && ui.button("Revert override").on_hover_text(
                    "Switch only this scene to Project Default UI. Its attachment is kept.",
                ).clicked()).then_some(Destination::Inherit)
                }
            });
        destination.map(|destination| {
            ui.close();
            PanelAction::NavigateDocument(destination)
        })
    }

    fn reference_label(&self) -> String {
        let count = self.references.len();
        let noun = if count == 1 { "scene" } else { "scenes" };
        format!("Used by {count} {noun}")
    }
}

impl<'a> Widgets<'a> {
    pub(super) fn rebuild_document(
        &mut self,
        ui: &egui::Ui,
        filter: &str,
        search: &mut SearchBuffer,
    ) {
        let base = self.disclosure;
        let document = RowKind::Document;
        let document_matches = filter.is_empty()
            || matches_filter(filter, &["UI Document", self.creation.document_id.as_str()]);
        self.rows.push(TreeRow {
            kind: document,
            depth: 0,
        });
        if self.is_collapsed(ui, document) && filter.is_empty() {
            return;
        }
        for layer in Layer::BUILTIN
            .into_iter()
            .chain(self.creation.document.named_pages())
        {
            let start = self.rows.len();
            let page = RowKind::Page(layer);
            let page_matches = document_matches || matches_filter(filter, &[&layer_label(layer)]);
            self.rows.push(TreeRow {
                kind: page,
                depth: 1,
            });
            if !self.is_collapsed(ui, page) || !filter.is_empty() {
                let widget_filter = if page_matches {
                    search.matching_page_filter(self.creation.document)
                } else {
                    WidgetFilter::Matches(filter)
                };
                append_page(
                    &mut self.rows,
                    &self.children,
                    layer,
                    2,
                    widget_filter,
                    &|node| collapsed(ui, RowKind::Widget(node).id(base), false),
                    search,
                );
            }
            if !page_matches && self.rows.len() == start + 1 {
                self.rows.pop();
            }
        }
        let references = RowKind::References;
        let start = self.rows.len();
        self.rows.push(TreeRow {
            kind: references,
            depth: 1,
        });
        let tree = self.document_tree.as_ref().unwrap();
        let reference_label = tree.reference_label();
        let group_matches = document_matches || matches_filter(filter, &[&reference_label]);
        if !self.is_collapsed(ui, references) || !filter.is_empty() {
            for scene in &tree.references {
                if group_matches || matches_filter(filter, &[&scene.title, &scene.id]) {
                    self.rows.push(TreeRow {
                        kind: RowKind::Scene(scene),
                        depth: 2,
                    });
                }
            }
        }
        if !group_matches && self.rows.len() == start + 1 {
            self.rows.pop();
        }
        if !document_matches && self.rows.len() == 1 {
            self.rows.clear();
        }
    }

    pub(super) fn select_document_row(
        &self,
        ui: &egui::Ui,
        row: RowKind<'a>,
        activate: bool,
    ) -> Option<PanelAction> {
        if let RowKind::Widget(node) = row {
            return Some(PanelAction::Select(node.id));
        }
        let destination = match row {
            RowKind::Document => {
                if activate {
                    self.set_collapsed(ui, row, false);
                }
                Destination::Document
            }
            RowKind::Page(layer) => {
                self.set_collapsed(ui, row, false);
                Destination::Page(layer)
            }
            RowKind::References => {
                if activate && !self.filtered {
                    self.set_collapsed(ui, row, !self.is_collapsed(ui, row));
                }
                Destination::Browse(None)
            }
            RowKind::Scene(scene) if activate && scene.id != self.creation.scene.id => {
                Destination::Reference(scene.id.clone())
            }
            RowKind::Scene(scene) => Destination::Browse(Some(scene.id.clone())),
            RowKind::Widget(_) => unreachable!(),
        };
        Some(PanelAction::NavigateDocument(destination))
    }

    pub(super) fn show_document_row(
        &self,
        ui: &mut egui::Ui,
        row: TreeRow<'a>,
        tree_focus: bool,
    ) -> Option<PanelAction> {
        let tree = self.document_tree.as_ref()?;
        let kind = row.kind;
        let id = kind.id(self.disclosure);
        let text: Cow<'_, str>;
        let (label, compact_label, paint): (&str, Option<&str>, fn(&egui::Ui, egui::Pos2)) =
            match kind {
                RowKind::Document => ("UI Document", Some("UI"), icons::document),
                RowKind::Page(page) => {
                    text = Cow::Owned(layer_label(page));
                    (text.as_ref(), None, icons::page)
                }
                RowKind::References => {
                    text = Cow::Owned(tree.reference_label());
                    (text.as_ref(), None, icons::references)
                }
                RowKind::Scene(scene) => {
                    let disambiguate = scene_title_collides(scene, &self.creation.project.scenes);
                    text = scene_caption(scene, disambiguate);
                    (
                        text.as_ref(),
                        disambiguate.then_some(scene.id.as_str()),
                        icons::reference,
                    )
                }
                RowKind::Widget(_) => unreachable!(),
            };
        let selected = self
            .active_index()
            .is_some_and(|index| self.rows[index].kind.id(self.disclosure) == id);
        let metadata = matches!(kind, RowKind::Document)
            .then(|| tree.shared.then_some("Shared").or(tree.binding))
            .flatten();
        ui.push_id(id, |ui| {
            ui.horizontal(|ui| {
                let height = hierarchy_row_height(ui);
                let is_document = matches!(kind, RowKind::Document);
                let compact_page = matches!(kind, RowKind::Page(_))
                    && ui
                        .available_rect_before_wrap()
                        .intersect(ui.clip_rect())
                        .width()
                        < 86.0;
                if compact_page {
                    ui.spacing_mut().item_spacing.x = 2.0;
                }
                let menu_width = if is_document {
                    inspector_button_width(ui, "...") + ui.spacing().item_spacing.x
                } else {
                    0.0
                };
                hierarchy_indent(ui, row.depth, menu_width);
                let collapsible = self.has_children(kind) && !self.filtered;
                let collapsed = self.is_collapsed(ui, kind);
                if hierarchy_disclosure(ui, height, collapsible.then_some(collapsed)) {
                    self.set_collapsed(ui, kind, !collapsed);
                    ui.ctx().request_repaint();
                }
                let available = ui
                    .available_rect_before_wrap()
                    .intersect(ui.clip_rect())
                    .width();
                let show_menu = is_document && available >= menu_width + 52.0;
                let badge = metadata
                    .filter(|_| show_menu && available >= 158.0)
                    .and_then(|label| {
                        document_scope_badge(ui, label, available - menu_width - 52.0)
                    });
                let reserved = if show_menu {
                    menu_width + badge.as_ref().map_or(0.0, |(_, width)| *width)
                } else {
                    0.0
                };
                let width = (available - reserved).max(0.0);
                let response = ui
                    .allocate_ui_with_layout(
                        egui::vec2(width, height),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_width(width);
                            if compact_page {
                                ui.spacing_mut().button_padding.x = 2.0;
                                return ui.add(
                                    egui::Button::selectable(selected, label)
                                        .truncate()
                                        .min_size(egui::vec2(width, height)),
                                );
                            }
                            selectable_hierarchy_row(
                                ui,
                                height,
                                label,
                                |_, _| compact_label.map(Cow::Borrowed),
                                selected,
                                egui::Sense::click(),
                                paint,
                            )
                        },
                    )
                    .inner;
                let mut action = None;
                if is_document {
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        let scope = if tree.shared {
                            "Shared UI document. Changes apply to every scene that uses it."
                        } else {
                            "Scene-specific UI document. Changes apply only to this scene."
                        };
                        let actions = if show_menu {
                            "Open Document actions for more options."
                        } else {
                            "Press Shift+F10 for document actions."
                        };
                        node.set_description(format!(
                            "{scope} Edit in context opens this scene's UI settings. {actions}"
                        ));
                    });
                    let mut details = format!("{label}\n{}", self.creation.document_id);
                    if let Some(binding) = tree.binding {
                        details.push_str(&format!("\n{binding}"));
                    }
                    if tree.shared {
                        details.push_str("\nEdits to this document affect every listed scene.");
                    }
                    if !show_menu {
                        details.push_str("\nRight-click or press Shift+F10 for document actions.");
                    }
                    response.clone().on_hover_text(details);
                    if let Some((badge, _)) = badge {
                        ui.label(badge);
                    }
                    if show_menu {
                        let menu = ui.menu_button("...", |ui| tree.actions(ui, false));
                        menu.response
                            .on_hover_text("Document actions")
                            .widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    ui.is_enabled(),
                                    "Document actions",
                                )
                            });
                        action = menu.inner.flatten();
                    }
                    let (popup, keyboard) = if show_menu {
                        (egui::Popup::context_menu(&response), false)
                    } else {
                        hierarchy_row_menu(&response, true, tree_focus && selected)
                    };
                    let context = popup.show(|ui| tree.actions(ui, keyboard));
                    action = action.or_else(|| context.and_then(|menu| menu.inner));
                } else {
                    response.clone().on_hover_text(label);
                }
                action.or_else(|| {
                    response
                        .clicked()
                        .then(|| self.select_document_row(ui, kind, true))
                        .flatten()
                })
            })
            .inner
        })
        .inner
    }
}

#[derive(Default)]
pub(super) struct SearchBuffer {
    text: String,
    component_roots: BTreeSet<WidgetId>,
    component_paths: Option<BTreeSet<WidgetId>>,
}

impl SearchBuffer {
    pub(super) fn find_component_roots(&mut self, creation: &WidgetCreation<'_>, filter: &str) {
        for (root, name) in creation.project.ui_component_roots(creation.document_id) {
            if self.contains(name, filter) {
                self.component_roots.insert(root);
            }
        }
    }

    pub(super) fn matches_component_root(&self, id: WidgetId) -> bool {
        self.component_roots.contains(&id)
    }

    fn matching_page_filter(&mut self, document: &Document) -> WidgetFilter<'static> {
        if self.component_roots.is_empty() {
            return WidgetFilter::Unfiltered;
        }
        self.component_paths.get_or_insert_with(|| {
            let parents: BTreeMap<_, _> = document
                .nodes
                .iter()
                .filter_map(|node| node.parent.map(|parent| (node.id, parent)))
                .collect();
            let mut paths = self.component_roots.clone();
            for root in &self.component_roots {
                let mut current = root;
                while let Some(parent) = parents.get(current) {
                    if !paths.insert(*parent) {
                        break;
                    }
                    current = parent;
                }
            }
            paths
        });
        WidgetFilter::MatchingPage
    }

    pub(super) fn on_component_path(&self, id: WidgetId) -> bool {
        self.component_paths
            .as_ref()
            .is_some_and(|paths| paths.contains(&id))
    }

    pub(super) fn contains(&mut self, value: &str, filter: &str) -> bool {
        if !value.is_ascii() {
            return value.to_lowercase().contains(filter);
        }
        self.text.clear();
        self.text.push_str(value);
        self.text.make_ascii_lowercase();
        self.text.contains(filter)
    }

    pub(super) fn contains_id(&mut self, id: WidgetId, filter: &str) -> bool {
        if !filter.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        self.text.clear();
        write!(&mut self.text, "{id}").expect("writing to a String cannot fail");
        self.text.contains(filter)
    }
}

fn matches_filter(filter: &str, values: &[&str]) -> bool {
    values
        .iter()
        .any(|value| value.to_lowercase().contains(filter))
}
