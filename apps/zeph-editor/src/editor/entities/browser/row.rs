use std::{path::Path, sync::Arc};

use eframe::egui::{self, Pos2, Stroke, layers::ShapeIdx, pos2, vec2};
use zeph_render::editing::ReparentMode;
use zeph_render::{EntityScene, EntityVisual};

use super::super::{EntityEditor, creation::Availability, tree::Row};
use super::{InlineRename, PointerFrame, RenameEnd, RowAction, state};
use crate::editor::{
    assets::{AssetPicker, BrowserKind},
    theme,
};

pub(super) struct RowFrame<'a> {
    pub height: f32,
    pub rename: &'a mut Option<InlineRename>,
    pub pointer: Option<&'a mut PointerFrame>,
    pub paints: Vec<RowPaint>,
    pub script_drop_root: Option<&'a Path>,
}

pub(super) struct RowPaint {
    node: usize,
    response: egui::Response,
    shapes: Option<SelectionShapes>,
}

struct SelectionShapes {
    rect: egui::Rect,
    painter: egui::Painter,
    galley: Arc<egui::Galley>,
    selected_style: egui::style::WidgetVisuals,
    hover_style: Option<egui::style::WidgetVisuals>,
    text_color: egui::Color32,
    accent_color: egui::Color32,
    hidden_color: egui::Color32,
    locked_color: egui::Color32,
    background: ShapeIdx,
    label: ShapeIdx,
    accent: ShapeIdx,
}

impl RowPaint {
    pub(super) fn paint(self, editor: &EntityEditor) {
        let tree = &editor.tree;
        let id = tree.id(self.node);
        let active = editor.selected() == Some(id);
        let selected = editor
            .active_selection()
            .is_some_and(|set| set.contains(id));
        self.response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                self.response.enabled(),
                selected,
                tree.name(self.node),
            )
        });
        if let Some(shapes) = self.shapes {
            let state = tree.editor_state(self.node);
            let color = if state.hidden || tree.inherited_hidden(self.node) {
                shapes.hidden_color
            } else if state.locked {
                shapes.locked_color
            } else if active {
                shapes.accent_color
            } else {
                shapes.text_color
            };
            shapes.paint(selected, active, color);
        }
    }
}

impl SelectionShapes {
    fn new(
        ui: &egui::Ui,
        response: &egui::Response,
        name: &str,
        icon: impl FnOnce(Pos2),
    ) -> Option<Self> {
        let rect = response.rect;
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let painter = ui.painter().clone();
        let background = painter.add(egui::Shape::Noop);
        icon(pos2(rect.left() + 10.0, rect.center().y));
        let galley = egui::WidgetText::from(name).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (rect.width() - 22.0).max(0.0),
            egui::TextStyle::Button,
        );
        Some(Self {
            rect,
            selected_style: ui.style().interact_selectable(response, true),
            hover_style: (response.hovered() || response.has_focus())
                .then(|| ui.style().interact_selectable(response, false)),
            text_color: ui.visuals().text_color(),
            accent_color: theme::accent(ui),
            hidden_color: theme::hidden(ui),
            locked_color: theme::locked(ui),
            background,
            label: painter.with_clip_rect(rect).add(egui::Shape::Noop),
            accent: painter.add(egui::Shape::Noop),
            painter,
            galley,
        })
    }

    fn paint(self, selected: bool, active: bool, color: egui::Color32) {
        let background = if selected {
            Some(self.selected_style)
        } else {
            self.hover_style
        };
        if let Some(visuals) = background {
            self.painter.set(
                self.background,
                egui::epaint::RectShape::new(
                    self.rect,
                    visuals.corner_radius,
                    visuals.weak_bg_fill,
                    visuals.bg_stroke,
                    egui::StrokeKind::Inside,
                ),
            );
        }
        let position = pos2(
            self.rect.left() + 19.0,
            self.rect.center().y - self.galley.size().y * 0.5,
        );
        self.painter.with_clip_rect(self.rect).set(
            self.label,
            egui::Shape::galley(position, self.galley, color),
        );
        if active {
            let x = self.rect.left() + 1.0;
            self.painter.set(
                self.accent,
                egui::Shape::line_segment(
                    [
                        pos2(x, self.rect.top() + 3.0),
                        pos2(x, self.rect.bottom() - 3.0),
                    ],
                    Stroke::new(1.5, self.accent_color),
                ),
            );
        }
    }
}

impl EntityEditor {
    pub(super) fn show_row(
        &mut self,
        ui: &mut egui::Ui,
        scene: &EntityScene,
        row: Row,
        frame: &mut RowFrame<'_>,
        availability: Option<Availability<'_>>,
    ) -> Option<RowAction> {
        let height = frame.height;
        let entity = &scene.entities[row.node];
        let id = self.tree.id(row.node);
        let name = self.tree.name(row.node);
        let state = self.tree.editor_state(row.node);
        let inherited = self.tree.inherited_hidden(row.node);
        let member = scene.prefab_member(id);
        let anchor = member.map_or(id, |member| member.anchor.as_str());
        let instance = scene
            .prefab_instances
            .iter()
            .find(|instance| instance.anchor == anchor);
        let overridden = member.is_some_and(|member| {
            instance.is_some_and(|instance| instance.overrides.contains_key(&member.source))
        });

        ui.push_id((self.scene_id.as_deref(), id), |ui| {
            ui.horizontal(|ui| {
                let buttons = availability.map_or(0.0, |_| state::row_controls_width(ui));
                hierarchy_indent(ui, row.depth, buttons);
                let collapsible = self.tree.has_children(row.node) && !self.tree.filtered();
                if hierarchy_disclosure(
                    ui,
                    height,
                    collapsible.then(|| self.tree.is_collapsed(row.node)),
                ) {
                    return Some(RowAction::Toggle(row.node));
                }
                if let Some(draft) = frame.rename.as_mut().filter(|draft| draft.entity == id) {
                    return draft.show(ui, height).and_then(|end| {
                        let draft = frame.rename.take().unwrap();
                        match end {
                            RenameEnd::Confirm if draft.name != draft.original => {
                                Some(RowAction::Rename {
                                    entity: draft.entity,
                                    name: draft.name,
                                })
                            }
                            RenameEnd::Confirm | RenameEnd::Cancel => Some(RowAction::EndRename),
                            RenameEnd::Blur => None,
                        }
                    });
                }

                let visual = entity
                    .components
                    .shared_visual_override()
                    .or_else(|| {
                        let source = entity.components.shared_visual_source()?;
                        self.tree.entity(scene, source)?.visual.as_ref()
                    })
                    .or(entity.visual.as_ref());
                let kind = EntityKind::of(visual);
                let sense = match (state.locked, collapsible) {
                    (false, _) if availability.is_some() => egui::Sense::click_and_drag(),
                    (false, _) => egui::Sense::click(),
                    (true, true) => egui::Sense::click(),
                    (true, false) => egui::Sense::hover(),
                };
                let width = (ui.available_width() - buttons).max(0.0);
                let (_, response) = ui.allocate_exact_size(vec2(width, height), sense);
                // Reserve the label before its controls in the accessibility tree.
                let _ = ui.ctx().accesskit_node_builder(response.id, |_| {});
                let shapes = SelectionShapes::new(ui, &response, name, |center| {
                    kind.paint(ui, center, instance.is_some(), overridden);
                });
                let response = response.on_hover_ui(|ui| {
                    ui.strong(name);
                    ui.label(format!("Type: {}", kind.label()));
                    ui.weak(format!("Entity ID: {id}"));
                    if let Some(parent) = self.tree.parent(row.node) {
                        ui.weak(format!("Parent: {}", self.tree.name(parent)));
                    }
                    if instance.is_some() {
                        ui.label(match (member, overridden) {
                            (None, _) => "Prefab instance",
                            (_, true) => "Prefab overrides",
                            _ => "Linked prefab member",
                        });
                    }
                    if let Some(visibility) = state::visibility_status(state.hidden, inherited) {
                        ui.label(visibility);
                    }
                    if state.locked {
                        ui.label("Locked for selection");
                    }
                });
                if let Some(pointer) = frame.pointer.as_deref_mut() {
                    pointer.row(
                        response.rect.intersect(ui.clip_rect()),
                        Some(row.node),
                        &self.tree.drag_scope,
                        !state.locked,
                    );
                }
                let action = if let Some(state) =
                    availability.and_then(|_| state::row_controls(ui, height, state, inherited))
                {
                    Some(RowAction::SetEditorState {
                        entity: id.to_owned(),
                        state,
                    })
                } else if !state.locked
                    && let Some(root) = frame.script_drop_root
                    && let Some(asset) = AssetPicker::drop_on(ui, &response, Some(root), |asset| {
                        matches!(asset.kind, BrowserKind::Script | BrowserKind::Plugin)
                    })
                {
                    Some(RowAction::AttachScript {
                        entity: id.to_owned(),
                        asset,
                    })
                } else if collapsible
                    && response.double_clicked()
                    && ui.input(|input| input.modifiers.is_none())
                {
                    Some(RowAction::Toggle(row.node))
                } else if state.locked {
                    None
                } else if let Some(availability) = availability {
                    let context_action = egui::Popup::context_menu(&response)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| {
                            let catalog = ui.make_persistent_id("child-catalog");
                            if response.secondary_clicked() {
                                ui.data_mut(|data| data.remove::<bool>(catalog));
                            }
                            let catalog_open =
                                ui.data(|data| data.get_temp(catalog).unwrap_or(false));
                            let opening = !catalog_open && ui.button("Add child…").clicked();
                            if opening {
                                ui.data_mut(|data| data.insert_temp(catalog, true));
                            }
                            if catalog_open || opening {
                                return self
                                    .creation_catalog
                                    .search(ui, opening, availability)
                                    .map(|choice| RowAction::AddChild {
                                        parent: id.to_owned(),
                                        choice,
                                    });
                            }
                            let can_save_prefab = member.is_none()
                                && !scene.prefab_instances.iter().any(|instance| {
                                    self.tree
                                        .index(&instance.anchor)
                                        .is_some_and(|node| self.tree.in_subtree(node, row.node))
                                });
                            row_menu(
                                ui,
                                id,
                                member.is_some(),
                                entity.parent.is_some(),
                                self.tree.has_children(row.node),
                                can_save_prefab,
                            )
                        })
                        .and_then(|popup| popup.inner);
                    context_action
                        .or_else(|| response.clicked().then(|| RowAction::Select(id.to_owned())))
                } else {
                    response.clicked().then(|| RowAction::Select(id.to_owned()))
                };
                frame.paints.push(RowPaint {
                    node: row.node,
                    response,
                    shapes,
                });
                action
            })
            .inner
        })
        .inner
    }
}

fn row_menu(
    ui: &mut egui::Ui,
    id: &str,
    linked: bool,
    has_parent: bool,
    has_children: bool,
    can_save_prefab: bool,
) -> Option<RowAction> {
    let button = |ui: &mut egui::Ui, enabled, label| {
        let clicked = ui.add_enabled(enabled, egui::Button::new(label)).clicked();
        if clicked {
            ui.close();
        }
        clicked
    };
    if button(ui, true, "Rename") {
        return Some(RowAction::BeginRename(id.into()));
    }
    if button(ui, true, "Duplicate branch") {
        return Some(RowAction::Duplicate(id.into()));
    }
    if button(ui, true, "Copy branch") {
        return Some(RowAction::Copy(id.into()));
    }
    if button(ui, can_save_prefab, "Save Branch as Prefab…") {
        return Some(RowAction::SavePrefab(id.into()));
    }
    let move_to_root = ui
        .add_enabled_ui(!linked && has_parent, |ui| {
            ui.menu_button("Move to scene root", |ui| {
                [
                    (ReparentMode::KeepWorld, "Keep World"),
                    (ReparentMode::KeepLocal, "Keep Local"),
                ]
                .into_iter()
                .find_map(|(mode, label)| {
                    button(ui, true, label).then(|| RowAction::Reparent {
                        entity: id.into(),
                        parent: None,
                        mode,
                    })
                })
            })
            .inner
            .flatten()
        })
        .inner;
    if move_to_root.is_some() {
        return move_to_root;
    }
    ui.separator();
    button(ui, !linked && !has_children, "Delete entity").then(|| RowAction::Delete(id.into()))
}

const DISCLOSURE_WIDTH: f32 = 16.0;

pub(in crate::editor) fn hierarchy_row_height(ui: &egui::Ui) -> f32 {
    ui.spacing().interact_size.y.max(22.0)
}

pub(in crate::editor) fn hierarchy_indent(ui: &mut egui::Ui, depth: usize, trailing: f32) {
    let max_indent = (ui.available_width() - trailing - 86.0).max(0.0);
    ui.add_space((depth as f32 * 14.0).min(max_indent));
}

pub(in crate::editor) fn hierarchy_disclosure(
    ui: &mut egui::Ui,
    height: f32,
    collapsed: Option<bool>,
) -> bool {
    if let Some(collapsed) = collapsed {
        disclosure(ui, height, collapsed).clicked()
    } else {
        ui.add_space(DISCLOSURE_WIDTH + ui.spacing().item_spacing.x);
        false
    }
}

pub(in crate::editor) fn selectable_hierarchy_row(
    ui: &mut egui::Ui,
    height: f32,
    label: &str,
    selected: bool,
    sense: egui::Sense,
    icon: impl FnOnce(&egui::Ui, Pos2),
) -> egui::Response {
    let (_, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label,
        )
    });
    if let Some(shapes) = SelectionShapes::new(ui, &response, label, |center| icon(ui, center)) {
        let color = if selected {
            shapes.accent_color
        } else {
            shapes.text_color
        };
        shapes.paint(selected, selected, color);
    }
    response
}

fn disclosure(ui: &mut egui::Ui, height: f32, collapsed: bool) -> egui::Response {
    let label = if collapsed { "Expand" } else { "Collapse" };
    let (rect, response) =
        ui.allocate_exact_size(vec2(DISCLOSURE_WIDTH, height), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        if response.hovered() || response.has_focus() || response.is_pointer_button_down_on() {
            ui.painter().rect(
                rect,
                visuals.corner_radius,
                visuals.weak_bg_fill,
                visuals.bg_stroke,
                egui::StrokeKind::Inside,
            );
        }
        let points = if collapsed {
            [vec2(-2.0, -3.5), vec2(2.0, 0.0), vec2(-2.0, 3.5)]
        } else {
            [vec2(-3.5, -2.0), vec2(0.0, 2.0), vec2(3.5, -2.0)]
        };
        ui.painter().add(egui::Shape::line(
            points.map(|point| rect.center() + point).to_vec(),
            Stroke::new(1.35, visuals.fg_stroke.color),
        ));
    }
    response.on_hover_text(label)
}

enum EntityKind {
    Group,
    Cube,
    Mesh,
    Skinned,
    Sprite,
}

impl EntityKind {
    fn of(visual: Option<&EntityVisual>) -> Self {
        match visual {
            None => Self::Group,
            Some(EntityVisual::Cube) => Self::Cube,
            Some(EntityVisual::Mesh { .. }) => Self::Mesh,
            Some(EntityVisual::Skinned { .. }) => Self::Skinned,
            Some(EntityVisual::Sprite { .. }) => Self::Sprite,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Group => "Group",
            Self::Cube => "Cube",
            Self::Mesh => "Mesh",
            Self::Skinned => "Skinned mesh",
            Self::Sprite => "Sprite",
        }
    }

    fn paint(&self, ui: &egui::Ui, center: Pos2, linked: bool, overridden: bool) {
        let painter = ui.painter();
        let stroke = Stroke::new(
            1.1,
            if linked {
                theme::accent(ui)
            } else {
                ui.visuals().weak_text_color()
            },
        );
        if linked {
            paint_link(painter, center, stroke);
        } else if matches!(self, Self::Group) {
            paint_node(painter, center, stroke);
        } else if matches!(self, Self::Sprite) {
            painter.rect_stroke(
                egui::Rect::from_center_size(center, vec2(11.0, 8.0)),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
        } else {
            paint_cube(painter, center, stroke);
        }
        if overridden {
            painter.circle_filled(center + vec2(5.0, 4.5), 1.4, stroke.color);
        }
    }
}

fn paint_cube(painter: &egui::Painter, center: Pos2, stroke: Stroke) {
    let at = |x, y| center + vec2(x, y);
    let left = at(-5.0, -2.7);
    let right = at(5.0, -2.7);
    let bottom = at(0.0, 5.8);
    let join = at(0.0, 0.0);
    painter.add(egui::Shape::closed_line(
        vec![
            at(0.0, -5.5),
            right,
            at(5.0, 3.0),
            bottom,
            at(-5.0, 3.0),
            left,
        ],
        stroke,
    ));
    painter.add(egui::Shape::line(vec![left, join, right], stroke));
    painter.line_segment([join, bottom], stroke);
}

fn paint_node(painter: &egui::Painter, center: Pos2, stroke: Stroke) {
    let at = |x, y| center + vec2(x, y);
    let top = at(0.0, -3.8);
    let left = at(-4.2, 4.2);
    let right = at(4.2, 4.2);
    painter.line_segment([at(0.0, -1.7), at(0.0, 0.7)], stroke);
    painter.add(egui::Shape::line(
        vec![at(-4.2, 2.6), at(-4.2, 0.7), at(4.2, 0.7), at(4.2, 2.6)],
        stroke,
    ));
    painter.circle_stroke(top, 2.0, stroke);
    painter.circle_stroke(left, 1.6, stroke);
    painter.circle_stroke(right, 1.6, stroke);
}

fn paint_link(painter: &egui::Painter, center: Pos2, stroke: Stroke) {
    let at = |x, y| center + vec2(x, y);
    painter.add(egui::Shape::line(
        vec![
            at(0.8, -2.6),
            at(2.7, -4.5),
            at(4.5, -4.5),
            at(5.3, -3.7),
            at(5.3, -1.9),
            at(3.4, 0.0),
        ],
        stroke,
    ));
    painter.add(egui::Shape::line(
        vec![
            at(-0.8, 2.6),
            at(-2.7, 4.5),
            at(-4.5, 4.5),
            at(-5.3, 3.7),
            at(-5.3, 1.9),
            at(-3.4, 0.0),
        ],
        stroke,
    ));
    painter.line_segment([at(-2.3, 2.3), at(2.3, -2.3)], stroke);
}
