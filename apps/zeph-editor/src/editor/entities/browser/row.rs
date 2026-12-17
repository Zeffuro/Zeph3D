use std::{borrow::Cow, collections::HashMap, path::Path, sync::Arc};

use eframe::egui::{self, Pos2, Stroke, layers::ShapeIdx, pos2, vec2};
use zeph_render::editing::ReparentMode;
use zeph_render::{EntityScene, Scene};

use super::super::{EntityEditor, creation::Availability, tree::Row};
use super::{InlineRename, PointerFrame, RenameEnd, RowAction, icons::EntityKind, state};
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
    pub definition: Option<&'a Scene>,
    pub character_colliders: &'a HashMap<&'a str, bool>,
}

pub(super) struct RowPaint {
    node: usize,
    response: egui::Response,
    shapes: Option<SelectionShapes>,
    kind: EntityKind,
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
                format!("{}, {}", tree.name(self.node), self.kind.label()),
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
    fn new<'a>(
        ui: &egui::Ui,
        response: &egui::Response,
        name: &str,
        compact_name: impl FnOnce(&egui::Ui, &egui::Galley) -> Option<Cow<'a, str>>,
        icon: impl FnOnce(Pos2),
    ) -> Option<Self> {
        let rect = response.rect;
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let painter = ui.painter().clone();
        let background = painter.add(egui::Shape::Noop);
        icon(pos2(rect.left() + 10.0, rect.center().y));
        let layout = |text: &str| {
            egui::WidgetText::from(text).into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                (rect.width() - 22.0).max(0.0),
                egui::TextStyle::Button,
            )
        };
        let mut galley = layout(name);
        if galley.elided
            && let Some(short) = compact_name(ui, &galley)
        {
            galley = layout(&short);
        }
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
        let tree_focus = self.selected() == Some(id)
            && self
                .hierarchy_focus
                .is_some_and(|focus| ui.memory(|memory| memory.has_focus(focus)));

        ui.push_id((self.scene_id.as_deref(), id), |ui| {
            ui.horizontal(|ui| {
                let state_width = state::row_controls_width(ui);
                let compact = availability.is_some()
                    && ui.available_width()
                        < state_width + DISCLOSURE_WIDTH + ui.spacing().item_spacing.x + 52.0;
                let inline_controls = availability.is_some() && !compact;
                let buttons = if inline_controls { state_width } else { 0.0 };
                hierarchy_indent(ui, row.depth, buttons);
                let filtered = self.tree.filtered();
                let collapsible = !filtered && self.tree.has_children(row.node);
                if !filtered
                    && hierarchy_disclosure(
                        ui,
                        height,
                        collapsible.then(|| self.tree.is_collapsed(row.node)),
                    )
                {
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
                let kind = EntityKind::of(
                    entity,
                    visual,
                    frame.definition,
                    frame.character_colliders.get(id).copied(),
                );
                let sense = match (state.locked, collapsible) {
                    (false, _) if availability.is_some() => egui::Sense::click_and_drag(),
                    (false, _) => egui::Sense::click(),
                    (true, _) if compact || collapsible => egui::Sense::click(),
                    (true, _) => egui::Sense::hover(),
                };
                let width = (ui.available_width() - buttons).max(0.0);
                let (_, rect) = ui.allocate_space(vec2(width, height));
                let response = ui.interact(rect, ui.id().with("entity-row"), sense);
                // Reserve the label before its controls in the accessibility tree.
                let _ = ui.ctx().accesskit_node_builder(response.id, |_| {});
                let shapes = SelectionShapes::new(
                    ui,
                    &response,
                    name,
                    |ui, galley| numbered_caption(ui, name, galley),
                    |center| {
                        kind.paint(ui, center, instance.is_some(), overridden);
                    },
                );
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
                    if compact {
                        ui.weak("Right-click or press Shift+F10 for entity actions");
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
                let action = if let Some(state) = inline_controls
                    .then(|| state::row_controls(ui, height, state, inherited))
                    .flatten()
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
                } else if state.locked && !compact {
                    None
                } else if let Some(availability) = availability {
                    let (popup, keyboard) = hierarchy_row_menu(&response, compact, tree_focus);
                    let context_action = popup
                        .show(|ui| {
                            if compact {
                                if let Some(state) = state::menu_controls(ui, state, keyboard) {
                                    return Some(RowAction::SetEditorState {
                                        entity: id.to_owned(),
                                        state,
                                    });
                                }
                                if state.locked {
                                    return None;
                                }
                                ui.separator();
                            }
                            let catalog = ui.make_persistent_id("child-catalog");
                            if keyboard || response.secondary_clicked() {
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
                    context_action.or_else(|| {
                        (!state.locked && response.clicked())
                            .then(|| RowAction::Select(id.to_owned()))
                    })
                } else {
                    response.clicked().then(|| RowAction::Select(id.to_owned()))
                };
                frame.paints.push(RowPaint {
                    node: row.node,
                    response,
                    shapes,
                    kind,
                });
                action
            })
            .inner
        })
        .inner
    }
}

fn numbered_caption<'a>(
    ui: &egui::Ui,
    name: &'a str,
    galley: &egui::Galley,
) -> Option<Cow<'a, str>> {
    let row = galley.rows.first()?;
    let (ellipsis, shown) = row.glyphs.split_last()?;
    let visible_bytes: usize = shown.iter().map(|glyph| glyph.chr.len_utf8()).sum();
    let hidden = name.get(visible_bytes..)?;
    let digit = visible_bytes + hidden.find(|c: char| c.is_ascii_digit())?;
    let base = name[..digit].trim_end_matches(|c: char| c.is_ascii_digit());
    if base.bytes().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let end = name[digit..]
        .find(|c: char| !c.is_ascii_digit())
        .map_or(name.len(), |n| digit + n);
    let digits = &name[base.len()..end];

    let ellipsis = ellipsis.advance_width;
    let font = &galley.job.sections.first()?.format.font_id;
    let mut room = galley.job.wrap.max_width - 1.0;
    let mut tail = digits.len();
    ui.fonts_mut(|fonts| {
        for (index, digit) in digits.char_indices().rev() {
            room -= fonts.glyph_width(font, digit);
            if room < 0.0 {
                break;
            }
            if room >= ellipsis {
                tail = index;
            }
        }
    });
    if (0.0..ellipsis).contains(&room) {
        return Some(digits.into());
    }
    if tail == digits.len() {
        return Some(digits[digits.len() - 1..].into());
    }
    let prefix_bytes = shown
        .iter()
        .take_while(|glyph| glyph.max_x() <= room - ellipsis)
        .map(|glyph| glyph.chr.len_utf8())
        .sum();
    let prefix = zeph_ui::entry_prefix(base, prefix_bytes).trim_end();
    Some(format!("{prefix}…{}", &digits[tail..]).into())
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

pub(in crate::editor) fn hierarchy_row_menu(
    response: &egui::Response,
    compact: bool,
    tree_focus: bool,
) -> (egui::Popup<'_>, bool) {
    if !compact {
        return (
            egui::Popup::context_menu(response)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
            false,
        );
    }
    let keyboard = (response.has_focus() || tree_focus)
        && response
            .ctx
            .input_mut(|input| input.consume_key(egui::Modifiers::SHIFT, egui::Key::F10));
    let open = if keyboard || response.secondary_clicked() {
        response.request_focus();
        Some(egui::SetOpenCommand::Bool(true))
    } else {
        response
            .clicked()
            .then_some(egui::SetOpenCommand::Bool(false))
    };
    let popup = egui::Popup::menu(response)
        .open_memory(open)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    if popup.is_open()
        && response
            .ctx
            .input(|input| input.key_pressed(egui::Key::Escape))
    {
        response.request_focus();
    }
    (popup, keyboard)
}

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

pub(in crate::editor) fn selectable_hierarchy_row<'a>(
    ui: &mut egui::Ui,
    height: f32,
    label: &str,
    compact_label: impl FnOnce(&egui::Ui, &egui::Galley) -> Option<Cow<'a, str>>,
    selected: bool,
    sense: egui::Sense,
    icon: impl FnOnce(&egui::Ui, Pos2),
) -> egui::Response {
    let width = ui
        .available_rect_before_wrap()
        .intersect(ui.clip_rect())
        .width()
        .max(0.0);
    let (_, response) = ui.allocate_exact_size(vec2(width, height), sense);
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label,
        )
    });
    if let Some(shapes) = SelectionShapes::new(ui, &response, label, compact_label, |center| {
        icon(ui, center)
    }) {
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
