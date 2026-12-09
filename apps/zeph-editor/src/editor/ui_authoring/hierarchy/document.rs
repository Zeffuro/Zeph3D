use std::{borrow::Cow, fmt::Write as _};

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{RuntimeUiMode, Scene};
use zeph_ui::Layer;

use super::{RowKind, TreeRow, Widgets, append_page, collapsed, icons};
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
                append_page(
                    &mut self.rows,
                    &self.children,
                    layer,
                    2,
                    if page_matches { "" } else { filter },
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
                let trailing = if is_document { 24.0 } else { 0.0 };
                hierarchy_indent(ui, row.depth, trailing);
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
                let metadata = metadata.filter(|_| available >= 158.0);
                let show_menu = is_document && available >= trailing + 52.0;
                let reserved = if show_menu {
                    trailing + metadata.map_or(0.0, |_| 58.0)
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
                            selectable_hierarchy_row(
                                ui,
                                height,
                                label,
                                compact_label,
                                selected,
                                egui::Sense::click(),
                                paint,
                            )
                        },
                    )
                    .inner;
                let mut action = None;
                if is_document {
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
                    if let Some(metadata) = metadata {
                        ui.label(egui::RichText::new(metadata).small().strong());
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
pub(super) struct SearchBuffer(String);

impl SearchBuffer {
    pub(super) fn contains(&mut self, value: &str, filter: &str) -> bool {
        if !value.is_ascii() {
            return value.to_lowercase().contains(filter);
        }
        self.0.clear();
        self.0.push_str(value);
        self.0.make_ascii_lowercase();
        self.0.contains(filter)
    }

    pub(super) fn contains_id(&mut self, id: zeph_ui::WidgetId, filter: &str) -> bool {
        if !filter.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        self.0.clear();
        write!(&mut self.0, "{id}").expect("writing to a String cannot fail");
        self.0.contains(filter)
    }
}

fn matches_filter(filter: &str, values: &[&str]) -> bool {
    values
        .iter()
        .any(|value| value.to_lowercase().contains(filter))
}
