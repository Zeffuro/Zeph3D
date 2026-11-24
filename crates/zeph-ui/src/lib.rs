mod choices;
mod document;
mod layout;
pub mod menu;
mod scroll;
mod text_entry;

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use choices::{Lists, Press};
use document::{Index, validate_text};
use layout::Viewport;
use scroll::{Capture, Panels};

pub use choices::ChoiceRows;
pub use document::{
    Anchor, Choice, Direction, Document, Flow, Image, ImageAlpha, ImageFit, Intent, Layer,
    LayerConfig, LayerPolicy, Layout, MAX_CHOICES, MAX_DOCUMENT_BYTES, MAX_NODES,
    MAX_VISIBLE_CHOICES, Navigation, Node, SCHEMA_VERSION, Setting, ToggleSetting, Widget,
    WidgetId,
};
pub use layout::{Item, Rect};
pub use scroll::ScrollPanel;
pub use text_entry::{MAX_ENTRY_BYTES, TextEdit, TextMotion, TextView, entry_char, entry_prefix};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusEdgeKind {
    Explicit,
    Geometric,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct FocusEdge {
    pub from: WidgetId,
    pub to: WidgetId,
    pub direction: Direction,
    pub kind: FocusEdgeKind,
}

pub struct Ui {
    document: Document,
    index: Index,
    layers: Vec<Layer>,
    viewport: Option<Viewport>,
    items: Vec<Item>,
    focus: [Option<WidgetId>; 4],
    hover: Option<WidgetId>,
    hover_position: Option<[f32; 2]>,
    pointers: BTreeMap<u64, PointerCapture>,
    lists: Lists,
    scroll: Panels,
    entry: text_entry::Entry,
    control_hints: bool,
    layout_revision: u64,
    paint_revision: u64,
}

#[derive(Clone, Copy)]
struct PointerCapture {
    widget: WidgetId,
    horizontal_span: [f32; 2],
    choice: Option<Press>,
    panel: Option<Capture>,
}

enum NavigationTarget {
    Focus(FocusEdge),
    Slider(Slider),
    Choice(usize),
}

impl Ui {
    pub fn new(document: Document) -> Result<Self> {
        let index = Index::build(&document)?;
        let capacity = document.nodes.len();
        let mut layers = Vec::with_capacity(4);
        layers.push(Layer::Hud);
        Ok(Self {
            lists: Lists::new(&document),
            scroll: Panels::new(&document),
            entry: text_entry::Entry::default(),
            document,
            index,
            layers,
            viewport: None,
            items: Vec::with_capacity(capacity),
            focus: [None; 4],
            hover: None,
            hover_position: None,
            pointers: BTreeMap::new(),
            control_hints: true,
            layout_revision: 0,
            paint_revision: 0,
        })
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn replace_document(&mut self, document: Document) -> Result<()> {
        let index = Index::build(&document)?;
        self.lists = Lists::new(&document);
        self.scroll = Panels::new(&document);
        self.document = document;
        self.index = index;
        self.clear_pointers();
        self.finish_entry(false);
        self.reflow();
        Ok(())
    }

    pub fn layer(&self) -> Layer {
        self.layers.last().copied().unwrap_or_default()
    }

    pub fn set_layer(&mut self, layer: Layer) {
        if self.layer() == layer {
            return;
        }
        match layer {
            Layer::Hud => self.layers.truncate(1),
            Layer::Pause => {
                self.layers.truncate(1);
                self.layers.push(Layer::Pause);
            }
            Layer::Settings => {
                self.layers.truncate(1);
                self.layers.extend([Layer::Pause, Layer::Settings]);
            }
            Layer::Confirm => self.layers.push(Layer::Confirm),
        }
        // A release from the prior layer must never act on the newly exposed layer.
        self.pointers.clear();
        self.finish_entry(false);
        self.reflow();
        if let Some(id) = self.focus() {
            self.reveal_focus(id);
        }
    }

    pub fn layer_policy(&self) -> LayerPolicy {
        let mut combined = LayerPolicy::default();
        for layer in &self.layers {
            combined.include(self.policy(*layer));
        }
        combined
    }

    fn policy(&self, layer: Layer) -> LayerPolicy {
        self.index.configs[layer.index()]
            .and_then(|config| config.policy)
            .unwrap_or_else(|| layer.default_policy())
    }

    /// The viewport, safe-area insets, and pointer coordinates use target pixels.
    /// Insets are ordered left, top, right, bottom.
    pub fn layout(&mut self, extent: [f32; 2], scale: f32, insets: [f32; 4]) -> Result<()> {
        let viewport = Viewport::new(extent, scale, insets)?;
        if self.viewport != Some(viewport) {
            let first_layout = self.viewport.is_none();
            self.viewport = Some(viewport);
            self.reflow();
            if first_layout && let Some(id) = self.focus() {
                self.reveal_focus(id);
            }
        }
        Ok(())
    }

    fn layout_preview(
        &mut self,
        extent: [f32; 2],
        scale: f32,
        insets: [f32; 4],
        layer: Layer,
    ) -> Result<()> {
        let viewport = Viewport::new(extent, scale, insets)?;
        let layers: &[_] = match layer {
            Layer::Hud => &[Layer::Hud],
            Layer::Pause => &[Layer::Hud, Layer::Pause],
            Layer::Settings => &[Layer::Hud, Layer::Pause, Layer::Settings],
            Layer::Confirm => &[Layer::Hud, Layer::Pause, Layer::Settings, Layer::Confirm],
        };
        if self.viewport != Some(viewport) || self.layers != layers {
            self.viewport = Some(viewport);
            self.layers.clear();
            self.layers.extend_from_slice(layers);
            self.focus.fill(None);
            self.clear_pointers();
            self.reflow();
            if let Some(id) = self.focus() {
                self.reveal_focus(id);
            }
        }
        Ok(())
    }

    pub fn scale(&self) -> f32 {
        self.viewport.map_or(1.0, |viewport| viewport.scale)
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn layout_revision(&self) -> u64 {
        self.layout_revision
    }

    pub fn paint_revision(&self) -> u64 {
        self.paint_revision
    }

    pub fn set_text(&mut self, id: WidgetId, text: String) -> Result<()> {
        validate_text(&text)?;
        let node = self.node_mut(id)?;
        if node.text != text {
            node.text = text;
            self.invalidate_paint();
        }
        Ok(())
    }

    pub fn set_hidden(&mut self, id: WidgetId, hidden: bool) -> Result<()> {
        let node = self.node_mut(id)?;
        if node.hidden != hidden {
            node.hidden = hidden;
            self.reflow();
        }
        Ok(())
    }

    pub fn set_disabled(&mut self, id: WidgetId, disabled: bool) -> Result<()> {
        let node = self.node_mut(id)?;
        if node.disabled != disabled {
            node.disabled = disabled;
            self.reflow();
        }
        Ok(())
    }

    pub fn set_slider(&mut self, target: Setting, requested: f32) -> Result<()> {
        ensure!(requested.is_finite(), "invalid UI slider value");
        self.update_sliders(target, requested);
        Ok(())
    }

    pub fn toggle_value(&self, setting: ToggleSetting) -> bool {
        match setting {
            ToggleSetting::ControlHints => self.control_hints,
        }
    }

    pub fn set_toggle(&mut self, setting: ToggleSetting, checked: bool) {
        if self.toggle_value(setting) == checked {
            return;
        }
        match setting {
            ToggleSetting::ControlHints => self.control_hints = checked,
        }
        if self
            .document
            .nodes
            .iter()
            .any(|node| node.visible_if == Some(setting))
        {
            self.reflow();
        } else {
            self.invalidate_paint();
        }
    }

    fn update_sliders(&mut self, target: Setting, requested: f32) {
        let mut changed = self.lists.set_value(&self.document, target, requested);
        for node in &mut self.document.nodes {
            if let Widget::Slider {
                setting,
                min,
                max,
                value,
                ..
            } = &mut node.kind
                && *setting == target
            {
                let new = requested.clamp(*min, *max);
                changed |= new != *value;
                *value = new;
            }
        }
        if changed {
            self.invalidate_paint();
        }
    }

    pub fn focus(&self) -> Option<WidgetId> {
        self.navigation_layer()
            .and_then(|layer| self.focus[layer.index()])
    }

    pub fn hover(&self) -> Option<WidgetId> {
        self.hover
    }

    pub fn navigate(&mut self, direction: Direction) -> Option<Intent> {
        let focused = self.focus()?;
        let current = *self.navigation_item(focused)?;
        match self.navigation_target(current, direction)? {
            NavigationTarget::Focus(edge) => {
                self.change_focus(current.layer, edge.to);
                self.reveal_focus(edge.to);
                None
            }
            NavigationTarget::Slider(slider) => {
                self.reveal_focus(focused);
                self.change_slider(slider, slider.adjacent(direction == Direction::Right))
            }
            NavigationTarget::Choice(index) => {
                self.reveal_choice(current.node_index, index);
                self.reveal_focus(focused);
                None
            }
        }
    }

    pub fn focus_edge(&self, from: WidgetId, direction: Direction) -> Option<FocusEdge> {
        let current = *self.item(from)?;
        if !self.focusable(&current, self.navigation_layer()?) {
            return None;
        }
        match self.navigation_target(current, direction)? {
            NavigationTarget::Focus(edge) => Some(edge),
            NavigationTarget::Slider(_) | NavigationTarget::Choice(_) => None,
        }
    }

    fn navigation_target(&self, current: Item, direction: Direction) -> Option<NavigationTarget> {
        let node = &self.document.nodes[current.node_index];
        if let Some(to) = node.navigation.target(direction)
            && self.available(to, current.layer)
        {
            return Some(NavigationTarget::Focus(FocusEdge {
                from: current.id,
                to,
                direction,
                kind: FocusEdgeKind::Explicit,
            }));
        }
        if let Widget::Slider {
            setting,
            min,
            max,
            step,
            value,
        } = node.kind
            && matches!(direction, Direction::Left | Direction::Right)
        {
            return Some(NavigationTarget::Slider(Slider {
                setting,
                min,
                max,
                step,
                value,
            }));
        }
        if let Some(rows) = self.lists.view(&current, node) {
            let next = match direction {
                Direction::Up => rows.active.checked_sub(1),
                Direction::Down => (rows.active + 1 < rows.total).then_some(rows.active + 1),
                _ => None,
            };
            if let Some(next) = next {
                return Some(NavigationTarget::Choice(next));
            }
        }
        let to = self.geometric_target(current, direction)?;
        Some(NavigationTarget::Focus(FocusEdge {
            from: current.id,
            to,
            direction,
            kind: FocusEdgeKind::Geometric,
        }))
    }

    pub fn activate(&mut self) -> Option<Intent> {
        let focused = self.focus()?;
        if self.item(focused).is_none() {
            self.reveal_focus(focused);
            return None;
        }
        self.activation_intent(focused)
    }

    pub fn hit_test(&self, point: [f32; 2]) -> Option<WidgetId> {
        for layer in self.layers.iter().rev() {
            if let Some(item) = self.items.iter().rev().find(|item| {
                item.layer == *layer
                    && self.document.nodes[item.node_index].kind.interactive()
                    && item.rect.contains(point)
                    && item.clip.contains(point)
            }) {
                return item.enabled.then_some(item.id);
            }
            if self.policy(*layer).capture_pointer {
                break;
            }
        }
        None
    }

    pub fn captures(&self, pointer: u64) -> bool {
        self.pointers.contains_key(&pointer)
    }

    pub fn pointer_hover(&mut self, point: Option<[f32; 2]>) {
        self.hover_position = point.filter(|point| point.iter().all(|value| value.is_finite()));
        self.refresh_hover();
    }

    pub fn pointer_down(&mut self, pointer: u64, point: [f32; 2]) -> Option<Intent> {
        let hit = self.hit_test(point).and_then(|id| self.item(id)).copied();
        let panel = if hit.is_none_or(|item| {
            matches!(
                self.document.nodes[item.node_index].kind,
                Widget::Button { .. } | Widget::Toggle { .. }
            )
        }) {
            self.scroll_panel_at(point)
        } else {
            None
        };
        let id = hit
            .map(|item| item.id)
            .or_else(|| panel.map(|index| self.document.nodes[index].id))?;
        if self.captures(pointer) || self.pointers.values().any(|owner| owner.widget == id) {
            return None;
        }
        if panel.is_some_and(|panel| {
            self.pointers
                .values()
                .any(|owner| owner.panel.is_some_and(|capture| capture.panel == panel))
        }) {
            return None;
        }
        let capture = PointerCapture {
            widget: id,
            horizontal_span: hit.map_or([0.0; 2], |item| [item.rect.min[0], item.rect.max[0]]),
            choice: self
                .choice_rows(id)
                .and_then(|rows| rows.at(point))
                .map(|index| Press::new(index, point[1])),
            panel: panel.map(|panel| self.capture_panel(panel, point)),
        };
        self.pointers.insert(pointer, capture);
        if let Some(item) = hit {
            self.change_focus(item.layer, id);
            self.focus_text_at(id, point[0]);
        }
        self.slide_at(capture, point[0])
    }

    pub fn pointer_move(&mut self, pointer: u64, point: [f32; 2]) -> Option<Intent> {
        if !point.iter().all(|value| value.is_finite()) {
            return None;
        }
        let mut capture = *self.pointers.get(&pointer)?;
        if let Some(panel) = capture.panel.as_mut() {
            self.drag_panel(panel, point[1]);
            self.pointers.insert(pointer, capture);
            return None;
        }
        if capture.choice.is_some() {
            self.move_choice_capture(pointer, capture, point[1]);
            return None;
        }
        self.extend_text_at(capture.widget, point[0]);
        self.slide_at(capture, point[0])
    }

    pub fn pointer_up(&mut self, pointer: u64, point: [f32; 2]) -> Option<Intent> {
        let mut capture = self.pointers.remove(&pointer)?;
        let id = capture.widget;
        if !point.iter().all(|value| value.is_finite()) {
            return None;
        }
        if let Some(panel) = capture.panel.as_mut() {
            self.drag_panel(panel, point[1]);
            if panel.drag.moved {
                return None;
            }
        }
        if let Some(press) = capture.choice.as_mut() {
            self.drag_choice(id, press, point[1]);
            if press.drag.moved
                || self.hit_test(point) != Some(id)
                || self.choice_rows(id).and_then(|rows| rows.at(point)) != Some(press.index)
            {
                return None;
            }
            let index = self.item(id)?.node_index;
            self.reveal_choice(index, press.index);
            return self.activation_intent(id);
        }
        self.extend_text_at(id, point[0]);
        if self.hit_test(point) == Some(id)
            && let Some(intent) = self.activation_intent(id)
        {
            return Some(intent);
        }
        self.slide_at(capture, point[0])
    }

    pub fn pointer_cancel(&mut self, pointer: u64) {
        self.pointers.remove(&pointer);
    }

    pub fn clear_pointers(&mut self) {
        self.pointers.clear();
        self.pointer_hover(None);
    }

    fn slide_at(&mut self, capture: PointerCapture, x: f32) -> Option<Intent> {
        let item = self.item(capture.widget)?;
        let Widget::Slider {
            setting,
            min,
            max,
            step,
            value,
        } = self.document.nodes[item.node_index].kind
        else {
            return None;
        };
        let slider = Slider {
            setting,
            min,
            max,
            step,
            value,
        };
        let [left, right] = capture.horizontal_span;
        let fraction = ((x - left) / (right - left)).clamp(0.0, 1.0);
        self.change_slider(slider, slider.at(fraction))
    }

    fn change_slider(&mut self, slider: Slider, value: f32) -> Option<Intent> {
        if value == slider.value {
            return None;
        }
        self.update_sliders(slider.setting, value);
        Some(Intent::SetSetting {
            setting: slider.setting,
            value,
        })
    }

    fn activation_intent(&self, id: WidgetId) -> Option<Intent> {
        let item = self.item(id).filter(|item| item.enabled)?;
        match self.document.nodes[item.node_index].kind {
            Widget::Button { intent } => Some(intent),
            Widget::Toggle { setting } => Some(Intent::SetToggle {
                setting,
                checked: !self.toggle_value(setting),
            }),
            Widget::ChoiceList { setting, .. } => Some(Intent::SetSetting {
                setting,
                value: self.document.nodes[item.node_index].choices[self.choice_rows(id)?.active]
                    .value,
            }),
            _ => None,
        }
    }

    fn reflow(&mut self) {
        if let Some(viewport) = self.viewport {
            viewport.place(
                &self.document,
                &self.index,
                &self.layers,
                self.control_hints,
                &mut self.items,
                &mut self.scroll,
            );
        }
        for layer in &self.layers {
            if self.focus[layer.index()].is_none_or(|id| !self.available(id, *layer)) {
                self.focus[layer.index()] = self.default_focus(*layer);
            }
        }
        if self
            .entry_widget()
            .is_some_and(|id| self.focus() != Some(id))
        {
            self.finish_entry(false);
        }
        let items = &self.items;
        self.pointers.retain(|_, capture| {
            if let Some(panel) = capture.panel {
                return self.scroll.holds_capture(panel.panel);
            }
            items
                .iter()
                .any(|item| item.id == capture.widget && item.enabled)
        });
        self.refresh_hover();
        self.layout_revision = self.layout_revision.wrapping_add(1);
        self.invalidate_paint();
    }

    fn default_focus(&self, layer: Layer) -> Option<WidgetId> {
        let configured = self.index.configs[layer.index()].and_then(|config| config.focus);
        configured
            .filter(|id| self.available(*id, layer))
            .or_else(|| {
                self.items
                    .iter()
                    .chain(&self.scroll.offscreen)
                    .find(|item| self.focusable(item, layer))
                    .map(|item| item.id)
            })
    }

    fn navigation_layer(&self) -> Option<Layer> {
        self.layers.iter().rev().copied().find(|layer| {
            self.focus[layer.index()].is_some() || self.policy(*layer).capture_navigation
        })
    }

    fn geometric_target(&self, origin: Item, direction: Direction) -> Option<WidgetId> {
        let primary = usize::from(matches!(direction, Direction::Up | Direction::Down));
        let sign = if matches!(direction, Direction::Up | Direction::Left) {
            -1.0
        } else {
            1.0
        };
        let from = origin.rect.intersect(origin.clip).center();
        let panel = self
            .index
            .scroll_parent(origin.node_index)
            .filter(|_| primary == 1);
        self.items
            .iter()
            .chain(&self.scroll.offscreen)
            .filter(|item| item.id != origin.id && self.focusable(item, origin.layer))
            .filter_map(|item| {
                let to = item.rect.intersect(item.clip).center();
                let ahead = (to[primary] - from[primary]) * sign;
                let side = (to[1 - primary] - from[1 - primary]).abs();
                let outside = panel.is_some() && self.index.scroll_parent(item.node_index) != panel;
                (ahead > 0.0).then_some((outside, ahead + 2.0 * side, item.id))
            })
            .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)))
            .map(|(_, _, id)| id)
    }

    fn change_focus(&mut self, layer: Layer, id: WidgetId) {
        let selected = &mut self.focus[layer.index()];
        if *selected != Some(id) {
            *selected = Some(id);
            self.invalidate_paint();
        }
    }

    fn refresh_hover(&mut self) {
        let hovered = self.hover_position.and_then(|point| self.hit_test(point));
        if hovered != self.hover {
            self.hover = hovered;
            self.invalidate_paint();
        }
    }

    fn item(&self, id: WidgetId) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }

    fn available(&self, id: WidgetId, layer: Layer) -> bool {
        self.navigation_item(id)
            .is_some_and(|item| self.focusable(item, layer))
    }

    fn navigation_item(&self, id: WidgetId) -> Option<&Item> {
        self.item(id)
            .or_else(|| self.scroll.offscreen.iter().find(|item| item.id == id))
    }

    fn focusable(&self, item: &Item, layer: Layer) -> bool {
        item.layer == layer
            && item.enabled
            && self.document.nodes[item.node_index].kind.interactive()
    }

    fn node_mut(&mut self, id: WidgetId) -> Result<&mut Node> {
        let index = *self
            .index
            .ids
            .get(&id)
            .with_context(|| format!("unknown UI widget {id}"))?;
        Ok(&mut self.document.nodes[index])
    }

    fn invalidate_paint(&mut self) {
        self.paint_revision = self.paint_revision.wrapping_add(1);
    }
}

#[derive(Clone, Copy)]
struct Slider {
    setting: Setting,
    min: f32,
    max: f32,
    step: f32,
    value: f32,
}

impl Slider {
    fn at(self, fraction: f32) -> f32 {
        let value =
            f64::from(self.min) + f64::from(fraction) * (f64::from(self.max) - f64::from(self.min));
        let step = self.level(value).round();
        let stepped = self.value_at(step);
        if (f64::from(self.max) - value).abs() < (f64::from(stepped) - value).abs() {
            self.max
        } else {
            stepped
        }
    }

    fn adjacent(self, forward: bool) -> f32 {
        let level = self.level(f64::from(self.value));
        let rounded = level.round();
        let aligned = (f64::from(self.min) + rounded * f64::from(self.step)) as f32 == self.value;
        let next = match (forward, aligned) {
            (true, true) => rounded + 1.0,
            (false, true) => rounded - 1.0,
            (true, false) => level.ceil(),
            (false, false) => level.floor(),
        };
        self.value_at(next)
    }

    fn level(self, value: f64) -> f64 {
        (value - f64::from(self.min)) / f64::from(self.step)
    }

    fn value_at(self, level: f64) -> f32 {
        ((f64::from(self.min) + level * f64::from(self.step)) as f32).clamp(self.min, self.max)
    }
}

#[cfg(test)]
mod tests;
