use std::sync::Arc;

use eframe::egui::{self, Pos2, Stroke, layers::ShapeIdx, pos2, vec2};
use zeph_render::editing::ReparentMode;
use zeph_render::{EntityScene, EntityVisual};

use super::super::{ACCENT, EntityEditor, tree::Row};
use super::{InlineRename, PointerFrame, RenameEnd, RowAction, state};
use crate::editor::theme;

pub(super) struct RowFrame<'a> {
    pub height: f32,
    pub rename: &'a mut Option<InlineRename>,
    pub pointer: Option<&'a mut PointerFrame>,
    pub paints: Vec<RowPaint>,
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
                theme::HIDDEN
            } else if state.locked {
                theme::LOCKED
            } else if active {
                ACCENT
            } else {
                shapes.text_color
            };
            shapes.paint(selected, active, color);
        }
    }
}

impl SelectionShapes {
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
                    Stroke::new(1.5, ACCENT),
                ),
            );
        }
    }
}

impl EntityEditor {
    pub(super) fn show_row(
        &self,
        ui: &mut egui::Ui,
        scene: &EntityScene,
        row: Row,
        frame: &mut RowFrame<'_>,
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
                let buttons = state::row_controls_width(ui);
                let max_indent = (ui.available_width() - buttons - 86.0).max(0.0);
                let indent = (row.depth as f32 * 14.0).min(max_indent);
                ui.add_space(indent);
                if self.tree.has_children(row.node) && !self.tree.filtered() {
                    let collapsed = self.tree.is_collapsed(row.node);
                    if disclosure(ui, height, collapsed).clicked() {
                        return Some(RowAction::Toggle(row.node));
                    }
                } else {
                    ui.add_space(DISCLOSURE_WIDTH + ui.spacing().item_spacing.x);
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
                let sense = if state.locked {
                    egui::Sense::hover()
                } else {
                    egui::Sense::click_and_drag()
                };
                let width = (ui.available_width() - buttons).max(0.0);
                let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
                // Reserve the label before its controls in the accessibility tree.
                let _ = ui.ctx().accesskit_node_builder(response.id, |_| {});
                let shapes = ui.is_rect_visible(rect).then(|| {
                    // Keep the deferred shapes in their original paint order.
                    let painter = ui.painter().clone();
                    let background = painter.add(egui::Shape::Noop);
                    kind.paint(
                        ui,
                        pos2(rect.left() + 10.0, rect.center().y),
                        instance.is_some(),
                        overridden,
                    );
                    let galley = egui::WidgetText::from(name).into_galley(
                        ui,
                        Some(egui::TextWrapMode::Truncate),
                        (width - 22.0).max(0.0),
                        egui::TextStyle::Button,
                    );
                    SelectionShapes {
                        rect,
                        selected_style: ui.style().interact_selectable(&response, true),
                        hover_style: (response.hovered() || response.has_focus())
                            .then(|| ui.style().interact_selectable(&response, false)),
                        text_color: ui.visuals().text_color(),
                        background,
                        label: painter.with_clip_rect(rect).add(egui::Shape::Noop),
                        accent: painter.add(egui::Shape::Noop),
                        painter,
                        galley,
                    }
                });
                let response = response.on_hover_ui(|ui| {
                    ui.strong(name);
                    ui.label(format!("Type · {}", kind.label()));
                    ui.weak(format!("Entity ID · {id}"));
                    if let Some(parent) = self.tree.parent(row.node) {
                        ui.weak(format!("Parent · {}", self.tree.name(parent)));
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
                let action = if let Some(state) = state::row_controls(ui, height, state, inherited)
                {
                    Some(RowAction::SetEditorState {
                        entity: id.to_owned(),
                        state,
                    })
                } else if state.locked {
                    None
                } else {
                    let mut context_action = None;
                    response.context_menu(|ui| {
                        context_action = row_menu(
                            ui,
                            id,
                            member.is_some(),
                            entity.parent.is_some(),
                            self.tree.has_children(row.node),
                        );
                    });
                    context_action
                        .or_else(|| response.clicked().then(|| RowAction::Select(id.to_owned())))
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
) -> Option<RowAction> {
    let button = |ui: &mut egui::Ui, enabled, label| {
        let clicked = ui.add_enabled(enabled, egui::Button::new(label)).clicked();
        if clicked {
            ui.close();
        }
        clicked
    };
    if button(ui, true, "Add child") {
        return Some(RowAction::AddChild(id.into()));
    }
    if button(ui, true, "Rename") {
        return Some(RowAction::BeginRename(id.into()));
    }
    if button(ui, true, "Duplicate branch") {
        return Some(RowAction::Duplicate(id.into()));
    }
    if button(ui, true, "Copy branch") {
        return Some(RowAction::Copy(id.into()));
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
}

impl EntityKind {
    fn of(visual: Option<&EntityVisual>) -> Self {
        match visual {
            None => Self::Group,
            Some(EntityVisual::Cube) => Self::Cube,
            Some(EntityVisual::Mesh { .. }) => Self::Mesh,
            Some(EntityVisual::Skinned { .. }) => Self::Skinned,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Group => "Group",
            Self::Cube => "Cube",
            Self::Mesh => "Mesh",
            Self::Skinned => "Skinned mesh",
        }
    }

    fn paint(&self, ui: &egui::Ui, center: Pos2, linked: bool, overridden: bool) {
        let painter = ui.painter();
        let stroke = Stroke::new(
            1.1,
            if linked {
                ACCENT
            } else {
                ui.visuals().weak_text_color()
            },
        );
        if linked {
            paint_link(painter, center, stroke);
        } else if matches!(self, Self::Group) {
            paint_node(painter, center, stroke);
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
