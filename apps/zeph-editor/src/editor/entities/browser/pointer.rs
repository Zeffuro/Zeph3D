use std::sync::Arc;

use eframe::egui;
use zeph_render::EntityScene;
use zeph_render::editing::ReparentMode;

use super::RowAction;
use crate::editor::entities::Tree;
use crate::editor::theme;

pub(in crate::editor) struct DraggedEntity {
    pub scene: String,
    pub id: String,
    pub scope: Arc<()>,
}

pub(in crate::editor::entities) struct RowDrag {
    scope: Arc<()>,
    source: usize,
    origin: egui::Pos2,
    moved: bool,
    payload_started: bool,
}

pub(super) struct PointerFrame {
    press: Option<egui::Pos2>,
    position: Option<egui::Pos2>,
    released: bool,
    mode: ReparentMode,
    capture: Option<RowDrag>,
    target: Option<(Option<usize>, egui::Rect)>,
}

pub(super) struct Outcome {
    pub capture: Option<RowDrag>,
    pub action: Option<RowAction>,
    pub dragging: bool,
    pub rejected: Option<&'static str>,
}

impl PointerFrame {
    pub fn read(ui: &egui::Ui, capture: Option<RowDrag>, scope: &Arc<()>) -> Option<Self> {
        if !ui.is_enabled() {
            return None;
        }
        let mut capture = capture.filter(|drag| {
            // egui consumes Escape before the Hierarchy sees it when a payload exists.
            Arc::ptr_eq(scope, &drag.scope)
                && (!drag.payload_started
                    || egui::DragAndDrop::has_payload_of_type::<DraggedEntity>(ui.ctx()))
        });
        let (press, position, released, mode) = ui.input(|input| {
            if !input.focused || input.key_pressed(egui::Key::Escape) {
                return None;
            }
            let mut press = None;
            let mut release = None;
            for event in &input.events {
                if let egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers,
                } = event
                {
                    if *pressed {
                        press = Some(*pos);
                        release = None;
                    } else {
                        release = Some((*pos, modifiers.alt));
                    }
                }
            }
            (input.pointer.primary_down() || release.is_some()).then_some((
                press,
                release
                    .map(|(pos, _)| pos)
                    .or_else(|| input.pointer.interact_pos()),
                release.is_some(),
                if release.map_or(input.modifiers.alt, |(_, alt)| alt) {
                    ReparentMode::KeepLocal
                } else {
                    ReparentMode::KeepWorld
                },
            ))
        })?;
        if press.is_some() {
            capture = None;
        }
        let on_layer = |point| ui.ctx().layer_id_at(point) == Some(ui.layer_id());
        let press = press.filter(|&point| on_layer(point) && ui.clip_rect().contains(point));
        if capture.is_none() && press.is_none() {
            return None;
        }
        Some(Self {
            press,
            position: position.filter(|&point| on_layer(point)),
            released,
            mode,
            capture,
            target: None,
        })
    }

    pub fn row(&mut self, rect: egui::Rect, node: Option<usize>, scope: &Arc<()>, can_drag: bool) {
        // A press and the first motion can arrive in the same frame.
        if can_drag
            && let Some(origin) = self.press.filter(|&point| rect.contains(point))
            && let Some(source) = node
        {
            self.capture = Some(RowDrag {
                scope: scope.clone(),
                source,
                origin,
                moved: false,
                payload_started: false,
            });
        }
        if self.position.is_some_and(|point| rect.contains(point)) {
            self.target = Some((node, rect));
        }
    }

    pub fn finish(
        mut self,
        ui: &egui::Ui,
        tree: &Tree,
        scene_id: &str,
        scene: &EntityScene,
    ) -> Outcome {
        let mut action = None;
        let mut dragging = false;
        let mut rejected = None;
        if self
            .capture
            .as_ref()
            .is_some_and(|drag| tree.is_locked(drag.source))
        {
            self.capture = None;
        }
        if let Some(drag) = &mut self.capture {
            drag.moved |= self
                .position
                .is_some_and(|point| point.distance_sq(drag.origin) >= 36.0);
            dragging = drag.moved;
            if dragging && !egui::DragAndDrop::has_any_payload(ui.ctx()) {
                egui::DragAndDrop::set_payload(
                    ui.ctx(),
                    DraggedEntity {
                        scene: scene_id.to_owned(),
                        id: tree.id(drag.source).to_owned(),
                        scope: Arc::clone(&drag.scope),
                    },
                );
                drag.payload_started = true;
            }
            if dragging && let Some((parent, rect)) = self.target {
                let entity = tree.id(drag.source);
                let reason = if scene.prefab_member(entity).is_some() {
                    Some("Detach the prefab before moving a linked member.")
                } else if tree.parent(drag.source) == parent {
                    Some("The entity already has this parent.")
                } else if parent.is_some_and(|node| tree.in_subtree(node, drag.source)) {
                    Some("An entity cannot be parented to itself or its descendants.")
                } else {
                    None
                };
                let color = if reason.is_some() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
                    ui.visuals().error_fg_color
                } else {
                    theme::accent(ui)
                };
                ui.painter().rect_stroke(
                    rect,
                    2.0,
                    egui::Stroke::new(1.0, color),
                    egui::StrokeKind::Inside,
                );
                if let Some(reason) = reason {
                    rejected = self.released.then_some(reason);
                } else if self.released {
                    action = Some(RowAction::Reparent {
                        entity: entity.to_owned(),
                        parent: parent.map(|node| tree.id(node).to_owned()),
                        mode: self.mode,
                    });
                }
                if !self.released {
                    let label = reason.unwrap_or(match self.mode {
                        ReparentMode::KeepWorld => "Keep World (Alt for Keep Local)",
                        ReparentMode::KeepLocal => "Keep Local",
                    });
                    drop_feedback(ui, rect, label, color);
                }
            }
        }
        Outcome {
            capture: if self.released { None } else { self.capture },
            action,
            dragging,
            rejected,
        }
    }
}

fn drop_feedback(ui: &egui::Ui, target: egui::Rect, label: &str, color: egui::Color32) {
    let bounds = ui.clip_rect();
    let font = egui::TextStyle::Small.resolve(ui.style());
    let inset = egui::vec2(6.0, 3.0);
    let width = (bounds.width() - 2.0 * inset.x).clamp(0.0, 250.0);
    let galley = ui.painter().layout(label.to_owned(), font, color, width);
    let size = galley.size() + inset * 2.0;
    let x = (target.right() - size.x).max(bounds.left());
    let above = target.top() - size.y - 2.0;
    let y = if above < bounds.top() {
        target.bottom() + 2.0
    } else {
        above
    };
    let rect = egui::Rect::from_min_size(egui::pos2(x, y), size);
    ui.painter()
        .rect_filled(rect, 3.0, ui.visuals().window_fill());
    ui.painter().galley(rect.min + inset, galley, color);
}
