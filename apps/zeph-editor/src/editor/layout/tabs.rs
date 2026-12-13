use std::collections::HashMap;

use eframe::egui;
use egui_dock::{DockState, Node, NodePath};

use super::Panel;

#[derive(Default)]
pub(in crate::editor) struct TabButtons(HashMap<Panel, egui::Response>);

#[derive(Default)]
pub(in crate::editor) struct TabHistory(HashMap<NodePath, Strip>);

struct Strip {
    active: Panel,
    width: f32,
    start: f32,
    size: f32,
    focus: Option<egui::Id>,
}

impl TabButtons {
    #[cfg(test)]
    pub fn button(&self, panel: Panel) -> &egui::Response {
        &self.0[&panel]
    }

    pub fn record(&mut self, panel: Panel, label: &str, response: &egui::Response) {
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), label)
        });
        if let Some(close) = response.ctx.read_response(close_id(response)) {
            close.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    close.enabled(),
                    format!("Close {label}"),
                )
            });
        }
        self.0.insert(panel, response.clone());
    }

    pub fn settle(
        &self,
        ctx: &egui::Context,
        docks: &mut DockState<Panel>,
        history: &mut TabHistory,
    ) {
        let focused = ctx.memory(|memory| memory.focused());
        let dragging = ctx.dragged_id().is_some() || ctx.drag_stopped_id().is_some();
        for (path, node) in docks.iter_all_nodes_mut() {
            let Node::Leaf(leaf) = node else { continue };
            let Some(&active) = leaf.tabs.get(leaf.active.0) else {
                continue;
            };
            let mut target = None;
            for panel in &leaf.tabs {
                if let Some(button) = self.0.get(panel) {
                    ctx.accesskit_node_builder(button.id, |node| {
                        node.set_role(egui::accesskit::Role::Tab);
                        node.set_selected(*panel == active);
                    });
                    if focused == Some(button.id) || focused == Some(close_id(button)) {
                        target = Some(button);
                    }
                }
            }

            let (Some(first), Some(selected)) = (self.0.get(&leaf.tabs[0]), self.0.get(&active))
            else {
                continue;
            };
            if dragging {
                continue;
            }
            // Relative positions stay constant while the user scrolls through other tabs.
            let width = leaf.rect.width();
            let state = Strip {
                active,
                width,
                start: (selected.rect.left() - first.rect.left()).round(),
                size: selected.rect.width().round(),
                focus: target.and(focused),
            };
            let previous = history.0.get(&path);
            let new_focus = target.is_some() && previous.is_none_or(|old| old.focus != state.focus);
            let changed = previous.is_none_or(|old| {
                old.active != active
                    || old.width != width
                    || old.start != state.start
                    || old.size != state.size
            });
            history.0.insert(path, state);
            if !changed && !new_focus {
                continue;
            }
            let target = target.filter(|_| new_focus).unwrap_or(selected);
            let start = target.rect.left() - first.rect.left();
            let spare = width - target.rect.width();
            let scroll = if spare < 0.0 && focused == Some(close_id(target)) {
                spare - start
            } else {
                leaf.scroll.clamp(-start, spare.max(0.0) - start)
            };
            if scroll != leaf.scroll {
                leaf.scroll = scroll;
                ctx.request_repaint();
            }
        }
    }
}

// egui_dock 0.20 exposes the title response but gives the close control a separate focus stop.
fn close_id(button: &egui::Response) -> egui::Id {
    button.id.with("close-button")
}
