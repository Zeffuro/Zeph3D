use std::collections::{BTreeMap, HashSet};

use crate::{Document, Item, Layer, Rect, Ui, WidgetId};

const ROW_PIXELS: f32 = 28.0;
pub(crate) const BAR_WIDTH: f32 = 8.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreviewScrollState(BTreeMap<WidgetId, f32>);

impl PreviewScrollState {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn retain_document(&mut self, document: &Document) {
        if self.is_empty() {
            return;
        }
        let scrollable: HashSet<_> = document
            .nodes
            .iter()
            .filter(|node| node.layout.scroll_y)
            .map(|node| node.id)
            .collect();
        self.0.retain(|id, _| scrollable.contains(id));
    }
}

pub struct PreviewScrollDrag {
    widget: WidgetId,
    layer: Layer,
    drag: Drag,
}

pub struct ScrollPanel {
    pub viewport: Rect,
    pub track: Rect,
    pub offset: f32,
    pub maximum: f32,
}

impl ScrollPanel {
    pub fn thumb(&self, scale: f32) -> Option<Rect> {
        if self.maximum <= 0.0 || self.track.is_empty() {
            return None;
        }
        let length = self.track.size()[1];
        let page = length / scale;
        Some(thumb_rect(
            self.track,
            page,
            self.maximum,
            self.offset,
            scale,
        ))
    }

    fn thumb_scroll_rate(&self, scale: f32) -> Option<(Rect, f32)> {
        let thumb = self.thumb(scale)?;
        let travel = self.track.size()[1] - thumb.size()[1];
        (travel > 0.0).then(|| (thumb, self.maximum * scale / travel))
    }
}

pub(crate) fn thumb_rect(track: Rect, page: f32, maximum: f32, offset: f32, scale: f32) -> Rect {
    let length = track.size()[1];
    let height = (length * page / (page + maximum)).max((8.0 * scale).min(length));
    let top = track.min[1] + (length - height) * offset / maximum;
    Rect {
        min: [track.min[0], top],
        max: [track.max[0], top + height],
    }
}

#[derive(Clone, Copy)]
struct Window {
    viewport: Rect,
    track: Rect,
    navigation: Rect,
    maximum: f32,
    enabled: bool,
}

#[derive(Default)]
struct Panel {
    offset: f32,
    window: Option<Window>,
}

pub(crate) struct Panels {
    panels: BTreeMap<usize, Panel>,
    pub offscreen: Vec<Item>,
}

impl Panels {
    pub fn new(document: &Document) -> Self {
        Self {
            panels: document
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, node)| node.layout.scroll_y)
                .map(|(index, _)| (index, Panel::default()))
                .collect(),
            offscreen: Vec::new(),
        }
    }

    pub fn reset_layout(&mut self) {
        self.offscreen.clear();
        for panel in self.panels.values_mut() {
            panel.window = None;
        }
    }

    pub fn place(
        &mut self,
        index: usize,
        region: Region,
        mut viewport: Rect,
        overflow: f32,
        scale: f32,
        enabled: bool,
    ) -> (Region, Rect, f32) {
        let panel = self.panels.get_mut(&index).expect("indexed scroll panel");
        let mut track = viewport;
        track.min[0] = viewport.max[0];
        if overflow > 0.0 {
            track.min[0] = (viewport.max[0] - BAR_WIDTH * scale).max(viewport.min[0]);
            viewport.max[0] = track.min[0];
        }
        let maximum = overflow / scale;
        panel.offset = panel.offset.min(maximum);
        let shift = panel.offset * scale;
        let navigation = viewport.intersect(region.navigation);
        let clip = viewport.intersect(region.clip);
        panel.window = Some(Window {
            viewport: clip,
            track,
            navigation,
            maximum,
            enabled,
        });
        let navigation = if navigation.is_empty() {
            navigation
        } else {
            Rect {
                min: [navigation.min[0], navigation.min[1] - shift],
                max: [
                    navigation.max[0],
                    navigation.max[1] + (overflow - shift).max(0.0),
                ],
            }
        };
        (Region { clip, navigation }, viewport, shift)
    }

    fn view(&self, index: usize) -> Option<ScrollPanel> {
        let panel = self.panels.get(&index)?;
        let window = panel.window?;
        Some(ScrollPanel {
            viewport: window.viewport,
            track: window.track,
            offset: panel.offset,
            maximum: window.maximum,
        })
    }

    pub fn holds_capture(&self, index: usize) -> bool {
        self.panels
            .get(&index)
            .and_then(|panel| panel.window)
            .is_some_and(|window| window.enabled)
    }

    fn move_by(&mut self, index: usize, pixels: f32, scale: f32) -> f32 {
        let Some(panel) = self.panels.get_mut(&index) else {
            return 0.0;
        };
        let Some(window) = panel.window.filter(|window| window.enabled) else {
            return 0.0;
        };
        let next = (panel.offset + pixels / scale).clamp(0.0, window.maximum);
        let moved = (next - panel.offset) * scale;
        panel.offset = next;
        moved
    }

    fn reveal(&mut self, index: usize, bounds: Rect, scale: f32) -> f32 {
        let Some(window) = self.panels.get(&index).and_then(|panel| panel.window) else {
            return 0.0;
        };
        let window = window.navigation;
        if window.is_empty() {
            return 0.0;
        }
        let top = bounds.min[1] - window.min[1];
        let bottom = bounds.max[1] - window.max[1];
        let delta = if top < 0.0 {
            top
        } else {
            bottom.max(0.0).min(top)
        };
        self.move_by(index, delta, scale)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Region {
    pub clip: Rect,
    pub navigation: Rect,
}

impl Region {
    pub fn clip_to(self, rect: Rect) -> Self {
        Self {
            clip: self.clip.intersect(rect),
            navigation: self.navigation.intersect(rect),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Drag {
    start_y: f32,
    last_y: f32,
    pub moved: bool,
}

impl Drag {
    pub fn new(y: f32) -> Self {
        Self {
            start_y: y,
            last_y: y,
            moved: false,
        }
    }

    pub fn motion(&mut self, y: f32, threshold: f32) -> f32 {
        if !self.moved && (y - self.start_y).abs() <= threshold {
            return 0.0;
        }
        self.moved = true;
        std::mem::replace(&mut self.last_y, y) - y
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Capture {
    pub panel: usize,
    pub drag: Drag,
    thumb_rate: Option<f32>,
}

impl Ui {
    pub(super) fn capture_panel(&self, panel: usize, point: [f32; 2]) -> Capture {
        let thumb_rate = self
            .scroll
            .view(panel)
            .filter(|view| view.track.contains(point))
            .and_then(|view| view.thumb_scroll_rate(self.scale()).map(|(_, rate)| rate));
        Capture {
            panel,
            drag: Drag::new(point[1]),
            thumb_rate,
        }
    }

    pub fn scroll_panel(&self, id: WidgetId) -> Option<ScrollPanel> {
        self.scroll.view(*self.index.ids.get(&id)?)
    }

    pub(crate) fn preview_scroll_offsets(&self) -> PreviewScrollState {
        PreviewScrollState(
            self.scroll
                .panels
                .iter()
                .filter(|(_, panel)| panel.offset > 0.0)
                .map(|(&index, panel)| (self.document.nodes[index].id, panel.offset))
                .collect(),
        )
    }

    pub(crate) fn restore_preview_scroll_offsets(&mut self, state: &PreviewScrollState) {
        let mut changed = false;
        for (&index, panel) in &mut self.scroll.panels {
            let id = self.document.nodes[index].id;
            let offset = state.0.get(&id).copied().unwrap_or_default();
            let offset = panel
                .window
                .map_or(offset, |window| offset.min(window.maximum));
            changed |= panel.offset != offset && panel.window.is_some();
            panel.offset = offset;
        }
        if changed {
            self.reflow();
        }
    }

    pub(crate) fn wheel_preview_panel(&mut self, panel: usize, rows: f32) {
        self.scroll_panels(panel, rows * ROW_PIXELS * self.scale());
    }

    pub(crate) fn preview_scrollbar_at(&self, point: [f32; 2]) -> Option<usize> {
        let panel = self.scroll_panel_at(point)?;
        let view = self.scroll.view(panel)?;
        view.thumb_scroll_rate(self.scale())?;
        view.track.contains(point).then_some(panel)
    }

    pub(crate) fn preview_scrollbar_press(
        &mut self,
        panel: usize,
        point: [f32; 2],
    ) -> PreviewScrollDrag {
        let scale = self.scale();
        let (thumb, rate) = self
            .scroll
            .view(panel)
            .and_then(|view| view.thumb_scroll_rate(scale))
            .expect("visible scroll track");
        let widget = self.document.nodes[panel].id;
        if !thumb.contains(point) {
            let delta = (point[1] - thumb.center()[1]) * rate;
            if self.scroll.move_by(panel, delta, scale) != 0.0 {
                self.reflow();
            }
        }
        PreviewScrollDrag {
            widget,
            layer: self.layer(),
            drag: Drag::new(point[1]),
        }
    }

    pub(crate) fn preview_scrollbar_drag(
        &mut self,
        capture: &mut PreviewScrollDrag,
        point: [f32; 2],
    ) -> bool {
        if capture.layer != self.layer() {
            return false;
        }
        let Some(item) = self.item(capture.widget) else {
            return false;
        };
        let panel = item.node_index;
        let scale = self.scale();
        let Some((_, rate)) = self
            .scroll
            .view(panel)
            .filter(|view| !view.track.intersect(item.clip).is_empty())
            .and_then(|view| view.thumb_scroll_rate(scale))
        else {
            return false;
        };
        let delta = capture.drag.motion(point[1], 0.0);
        if delta == 0.0 || self.scroll.move_by(panel, -delta * rate, scale) == 0.0 {
            return false;
        }
        self.reflow();
        true
    }

    pub(crate) fn scroll_panel_at(&self, point: [f32; 2]) -> Option<usize> {
        if self.scroll.panels.is_empty() {
            return None;
        }
        for layer in self.layers.iter().rev() {
            for item in self.items.iter().rev().filter(|item| {
                item.layer == *layer && item.rect.contains(point) && item.clip.contains(point)
            }) {
                let mut panel = if self.document.nodes[item.node_index].layout.scroll_y {
                    Some(item.node_index)
                } else {
                    self.index.scroll_parent(item.node_index)
                };
                while let Some(index) = panel {
                    let window = self.scroll.panels[&index]
                        .window
                        .expect("layout for visible item");
                    if window.enabled
                        && window.maximum > 0.0
                        && (window.viewport.contains(point) || window.track.contains(point))
                    {
                        return Some(index);
                    }
                    panel = self.index.scroll_parent(index);
                }
                if self.document.nodes[item.node_index].kind.interactive() {
                    return None;
                }
            }
            if self.policy(*layer).capture_pointer {
                break;
            }
        }
        None
    }

    pub(crate) fn scroll_at(&mut self, point: [f32; 2], rows: f32) -> bool {
        if self.scroll_choices(point, rows) {
            return true;
        }
        let Some(panel) = self.scroll_panel_at(point) else {
            return false;
        };
        self.wheel_preview_panel(panel, rows);
        true
    }

    pub(super) fn drag_panel(&mut self, capture: &mut Capture, y: f32) {
        let scale = self.scale();
        if let Some(rate) = capture.thumb_rate {
            let delta = capture.drag.motion(y, 0.0);
            if self.scroll.move_by(capture.panel, -delta * rate, scale) != 0.0 {
                self.reflow();
            }
        } else {
            let delta = capture.drag.motion(y, 6.0 * scale);
            self.scroll_panels(capture.panel, delta);
        }
    }

    fn scroll_panels(&mut self, index: usize, mut pixels: f32) {
        let scale = self.scale();
        let mut cursor = Some(index);
        let mut changed = false;
        while let Some(panel) = cursor.filter(|_| pixels != 0.0) {
            let moved = self.scroll.move_by(panel, pixels, scale);
            changed |= moved != 0.0;
            pixels = (pixels.abs() - moved.abs()).max(0.0).copysign(pixels);
            cursor = self.index.scroll_parent(panel);
        }
        if changed {
            self.reflow();
        }
    }

    pub(super) fn reveal_focus(&mut self, id: WidgetId) {
        let Some(item) = self.navigation_item(id).copied() else {
            return;
        };
        let mut cursor = self.index.scroll_parent(item.node_index);
        let mut bounds = self
            .lists
            .item_view(&item, &self.document.nodes[item.node_index])
            .and_then(|rows| {
                let slot = rows.active.checked_sub(rows.first)?;
                (slot < rows.visible.len()).then(|| rows.row_bounds(slot))
            })
            .unwrap_or(item.rect);
        let scale = self.scale();
        let mut changed = false;
        while let Some(panel) = cursor {
            let moved = self.scroll.reveal(panel, bounds, scale);
            bounds.min[1] -= moved;
            bounds.max[1] -= moved;
            changed |= moved != 0.0;
            cursor = self.index.scroll_parent(panel);
        }
        if changed {
            self.reflow();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_scroll_prunes_deleted_or_retyped_panels_before_id_reuse() -> anyhow::Result<()> {
        let mut document = Document::from_json(
            br#"{
               "schema_version": 1,
               "nodes": [
                   {"id": 1, "hidden": true, "layout": {"flow": "column", "scroll_y": true}},
                   {"id": 2, "layout": {"flow": "column"}},
                   {"id": 4, "layer": "settings", "layout": {"flow": "column", "scroll_y": true}}
               ]
            }"#,
        )?;
        let mut state =
            PreviewScrollState(BTreeMap::from([(1, 12.0), (2, 18.0), (3, 25.0), (4, 65.0)]));
        state.retain_document(&document);
        assert_eq!(state.0, BTreeMap::from([(1, 12.0), (4, 65.0)]));

        document.nodes[1].layout.scroll_y = true;
        state.retain_document(&document);
        assert_eq!(state.0, BTreeMap::from([(1, 12.0), (4, 65.0)]));
        assert!(!state.is_empty());
        document.nodes.clear();
        state.retain_document(&document);
        assert!(state.is_empty());
        Ok(())
    }

    #[test]
    fn nested_wheel_bubbles_at_limit_and_thumb_drags_clamp_after_resize() -> anyhow::Result<()> {
        let document = Document::from_json(
            br#"{
            "schema_version":1,
            "nodes":[
                {"id":1,"layout":{"flow":"column","scroll_y":true,"anchor":["stretch","stretch"]}},
                {"id":2,"parent":1,"kind":{"type":"label"},"layout":{"size":[240,24]}},
                {"id":3,"parent":1,"layout":{"flow":"column","scroll_y":true,"size":[240,60]}},
                {"id":4,"parent":3,"kind":{"type":"button","intent":"pause"}},
                {"id":5,"parent":3,"kind":{"type":"button","intent":"pause"}},
                {"id":6,"parent":3,"kind":{"type":"button","intent":"pause"}},
                {"id":7,"parent":1,"kind":{"type":"label"},"layout":{"size":[240,160]}}
            ]
        }"#,
        )?;
        let mut ui = Ui::new(document)?;
        ui.layout([300.0, 120.0], 1.0, [0.0; 4])?;
        assert_eq!(ui.focus(), Some(4));
        assert_eq!(ui.hit_test([20.0, 33.0]), Some(4));
        assert_eq!(ui.hit_test([20.0, 10.0]), None);
        assert!(ui.has_pointer_target([20.0, 10.0]));
        assert!(ui.scroll_at([20.0, 33.0], 3.0));
        assert_eq!(ui.scroll_panel(3).unwrap().offset, 48.0);
        assert_eq!(ui.scroll_panel(1).unwrap().offset, 36.0);
        let thumb = ui.scroll_panel(1).unwrap().thumb(1.0).unwrap().center();
        assert!(ui.has_pointer_target(thumb));
        ui.pointer_down(1, thumb);
        assert!(ui.captures(1));
        ui.pointer_up(1, [thumb[0], thumb[1] + 120.0]);
        assert_eq!(ui.scroll_panel(1).unwrap().offset, 124.0);
        ui.layout([300.0, 260.0], 1.0, [0.0; 4])?;
        assert_eq!(ui.scroll_panel(1).unwrap().offset, 0.0);
        assert!(ui.scroll_panel(1).unwrap().thumb(1.0).is_none());
        Ok(())
    }
}
