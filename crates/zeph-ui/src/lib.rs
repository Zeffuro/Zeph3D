mod button_appearance;
mod button_audio;
mod choices;
mod document;
mod item_scroll;
mod layout;
pub mod menu;
mod scroll;
mod sections;
mod text_effects;
mod text_entry;
mod text_format;
mod text_style;
mod widget_branch;
mod widget_instance;

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use choices::{Lists, Press};
use document::{Index, validate_text};
use layout::{Viewport, Visibility};
use scroll::{Capture, Panels};

pub use button_appearance::{
    ButtonAppearance, ButtonFills, ButtonFrame, ButtonSounds, MAX_BUTTON_APPEARANCES,
};
pub use button_audio::MAX_BUTTON_SOUND_EVENTS;
pub use choices::{ChoiceRows, ItemRows, MAX_VISIBLE_ITEM_ROWS, Rows, item_matches_filter};
pub use document::{
    Anchor, Choice, Direction, Document, Flow, Image, ImageAlpha, ImageFit, Intent, Layer,
    LayerConfig, LayerPolicy, Layout, MAX_BUTTON_ACTIONS, MAX_CHOICES, MAX_DOCUMENT_BYTES,
    MAX_NODES, MAX_PAGES, MAX_VISIBLE_CHOICES, Navigation, NineSlice, Node, PageId, SCHEMA_VERSION,
    Setting, TextFace, ToggleSetting, Widget, WidgetId,
};
pub use item_scroll::ItemScrollbar;
pub use layout::{Item, Rect};
mod progress;
pub use progress::{FillDirection, ProgressBar};
pub use scroll::{PreviewScrollDrag, PreviewScrollState, ScrollPanel};
pub use text_effects::{TextEffects, TextOutline, TextShadow};
pub use text_entry::{MAX_ENTRY_BYTES, TextEdit, TextMotion, TextView, entry_char, entry_prefix};
pub use text_format::{TextAlignment, TextFormat};
pub use text_style::{MAX_TEXT_STYLES, TextStyle};
pub use widget_branch::{WIDGET_BRANCH_CLIPBOARD_PREFIX, WidgetBranch};
pub use widget_instance::WidgetInstance;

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
    focus: BTreeMap<Layer, WidgetId>,
    hover: Option<WidgetId>,
    hover_position: Option<[f32; 2]>,
    button_audio: button_audio::Events,
    pointers: BTreeMap<u64, PointerCapture>,
    lists: Lists,
    item_selections: Vec<(WidgetId, String)>,
    scroll: Panels,
    sections: sections::Sections,
    entry: text_entry::Entry,
    control_hints: bool,
    runtime_hidden: Vec<WidgetId>,
    script_flags: BTreeMap<WidgetId, (bool, bool)>,
    layout_revision: u64,
    paint_revision: u64,
}

#[derive(Clone, Copy)]
struct PointerCapture {
    widget: WidgetId,
    button_point: Option<[f32; 2]>,
    horizontal_span: [f32; 2],
    choice: Option<Press>,
    item_scroll: Option<item_scroll::Capture>,
    panel: Option<Capture>,
}

enum NavigationTarget {
    Focus(FocusEdge),
    Slider(Slider),
    Choice(usize),
}

impl Ui {
    pub fn new(mut document: Document) -> Result<Self> {
        let index = Index::build(&document)?;
        document.apply_text_styles();
        let capacity = document.nodes.len();
        let mut layers = Vec::with_capacity(4);
        layers.push(Layer::Hud);
        Ok(Self {
            lists: Lists::new(&document),
            item_selections: Vec::new(),
            scroll: Panels::new(&document),
            sections: sections::Sections::new(&document),
            entry: text_entry::Entry::default(),
            document,
            index,
            layers,
            viewport: None,
            items: Vec::with_capacity(capacity),
            focus: BTreeMap::new(),
            hover: None,
            hover_position: None,
            button_audio: Default::default(),
            pointers: BTreeMap::new(),
            control_hints: true,
            runtime_hidden: Vec::new(),
            script_flags: BTreeMap::new(),
            layout_revision: 0,
            paint_revision: 0,
        })
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn replace_document(&mut self, mut document: Document) -> Result<()> {
        let index = Index::build(&document)?;
        document.apply_text_styles();
        self.lists = Lists::new(&document);
        self.item_selections.clear();
        self.scroll = Panels::new(&document);
        self.sections.reset(&document);
        self.document = document;
        self.index = index;
        self.button_audio.clear();
        self.runtime_hidden.clear();
        self.script_flags.clear();
        self.focus
            .retain(|layer, _| self.document.has_layer(*layer));
        if !self.document.has_layer(self.layer()) {
            self.set_layer(self.document.startup_layer);
        }
        self.clear_pointers();
        self.finish_entry(false);
        self.reflow();
        Ok(())
    }

    pub fn layer(&self) -> Layer {
        self.layers.last().copied().unwrap_or_default()
    }

    pub fn set_layer(&mut self, layer: Layer) {
        if self.layer() == layer || !self.document.has_layer(layer) {
            return;
        }
        let previous = self.layer();
        self.layers.clear();
        self.layers.push(Layer::Hud);
        match layer {
            Layer::Hud => {}
            Layer::Pause => self.layers.push(Layer::Pause),
            Layer::Settings => self.layers.extend([Layer::Pause, Layer::Settings]),
            Layer::Confirm => {
                match previous {
                    Layer::Hud => {}
                    Layer::Pause => self.layers.push(Layer::Pause),
                    _ => self.layers.extend([Layer::Pause, Layer::Settings]),
                }
                self.layers.push(Layer::Confirm);
            }
            Layer::Named(_) => {
                self.layers.clear();
                self.layers.push(layer);
            }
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
        self.index
            .configs
            .get(&layer)
            .and_then(|config| config.policy)
            .unwrap_or_else(|| layer.default_policy())
    }

    /// The viewport, safe-area insets, and pointer coordinates use target pixels.
    /// Insets are ordered left, top, right, bottom.
    pub fn layout(&mut self, extent: [f32; 2], scale: f32, insets: [f32; 4]) -> Result<()> {
        let viewport = Viewport::new(extent, scale, insets)?;
        let leaving_preview = self.sections.preview.take().is_some();
        if self.viewport != Some(viewport) || leaving_preview {
            let first_layout = self.viewport.is_none();
            self.viewport = Some(viewport);
            self.reflow();
            if (first_layout || leaving_preview)
                && let Some(id) = self.focus()
            {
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
        expand_sections: bool,
        reveal_focus: bool,
    ) -> Result<()> {
        ensure!(
            self.document.has_layer(layer),
            "unknown UI page {}",
            layer.as_str()
        );
        let viewport = Viewport::new(extent, scale, insets)?;
        let layers: &[_] = match layer {
            Layer::Hud => &[Layer::Hud],
            Layer::Pause => &[Layer::Hud, Layer::Pause],
            Layer::Settings => &[Layer::Hud, Layer::Pause, Layer::Settings],
            Layer::Confirm => &[Layer::Hud, Layer::Pause, Layer::Settings, Layer::Confirm],
            Layer::Named(_) => std::slice::from_ref(&layer),
        };
        let preview_changed =
            self.sections.preview.replace(expand_sections) != Some(expand_sections);
        if self.viewport != Some(viewport) || self.layers != layers || preview_changed {
            self.viewport = Some(viewport);
            self.layers.clear();
            self.layers.extend_from_slice(layers);
            self.focus.clear();
            self.clear_pointers();
            self.reflow();
            if reveal_focus && let Some(id) = self.focus() {
                self.reveal_focus(id);
            }
        }
        Ok(())
    }

    fn set_preview_expanded_sections(&mut self, expanded: bool) {
        if self.sections.preview.is_some_and(|open| open != expanded) {
            self.sections.preview = Some(expanded);
            self.clear_pointers();
            self.reflow();
        }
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

    fn set_runtime_hidden(&mut self, hidden: &[WidgetId]) {
        if self.runtime_hidden == hidden {
            return;
        }
        self.runtime_hidden.clear();
        self.runtime_hidden.extend_from_slice(hidden);
        self.runtime_hidden.sort_unstable();
        self.runtime_hidden.dedup();
        if self.sections.preview.is_none() {
            self.cancel_masked_captures();
            self.reflow();
        }
    }

    fn cancel_masked_captures(&mut self) {
        let nodes = &self.document.nodes;
        let indices = &self.index.ids;
        self.pointers.retain(|_, capture| {
            let mut widget = Some(capture.widget);
            while let Some(id) = widget {
                if self.runtime_hidden.binary_search(&id).is_ok()
                    || self.script_flags.contains_key(&id)
                {
                    return false;
                }
                widget = indices.get(&id).and_then(|&index| nodes[index].parent);
            }
            true
        });
    }

    pub fn set_disabled(&mut self, id: WidgetId, disabled: bool) -> Result<()> {
        let node = self.node_mut(id)?;
        if node.disabled != disabled {
            node.disabled = disabled;
            self.reflow();
        }
        Ok(())
    }

    fn bind_script_widget_flags(&mut self, flags: &[(WidgetId, bool, bool)]) -> Result<()> {
        ensure!(
            flags
                .iter()
                .all(|(id, _, _)| self.index.ids.contains_key(id)),
            "missing script widget"
        );
        // Keep the script's starting flags separate from host visibility changes.
        for &(id, _, _) in flags {
            let node = self.node_mut(id)?;
            node.hidden = false;
            node.disabled = false;
        }
        self.apply_script_widget_flags(flags.iter().copied());
        Ok(())
    }

    fn apply_script_widget_flags(
        &mut self,
        flags: impl IntoIterator<Item = (WidgetId, bool, bool)>,
    ) {
        let next = flags
            .into_iter()
            .filter_map(|(id, hidden, disabled)| {
                (hidden || disabled).then_some((id, (hidden, disabled)))
            })
            .collect();
        if self.script_flags != next {
            self.script_flags = next;
            self.cancel_masked_captures();
            self.reflow();
        }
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
            .and_then(|layer| self.focus.get(&layer).copied())
    }

    pub fn hover(&self) -> Option<WidgetId> {
        self.hover
    }

    pub fn button_pressed(&self, widget: WidgetId) -> bool {
        self.pointers
            .values()
            .any(|capture| capture.widget == widget && self.pressed_capture(*capture))
    }

    pub fn navigate(&mut self, direction: Direction) -> Option<Intent> {
        let focused = self.focus()?;
        let current = *self.navigation_item(focused)?;
        match self.navigation_target(current, direction)? {
            NavigationTarget::Focus(edge) => {
                self.change_focus(current.layer, edge.to);
                self.reveal_active_item(edge.to);
                self.reveal_focus(edge.to);
                if edge.from != edge.to {
                    self.emit_button_sound(edge.to, |sounds| &sounds.focus);
                }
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
        let cursor = self
            .lists
            .view(&current, node)
            .map(|rows| (rows.active, rows.total))
            .or_else(|| {
                self.lists
                    .item_view(&current, node)
                    .map(|rows| (rows.active, rows.total))
            });
        if let Some((active, total)) = cursor {
            let next = match direction {
                Direction::Up => active.checked_sub(1),
                Direction::Down => (active + 1 < total).then_some(active + 1),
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
        self.reveal_active_item(focused);
        if self.item(focused).is_none() {
            self.reveal_focus(focused);
            return None;
        }
        if self.lists.data_item(focused, 0).is_some() {
            self.reveal_focus(focused);
        }
        self.activation_intent(focused)
    }

    pub fn has_pointer_target(&self, point: [f32; 2]) -> bool {
        self.hit_test(point).is_some() || self.scroll_panel_at(point).is_some()
    }

    pub fn hit_test(&self, point: [f32; 2]) -> Option<WidgetId> {
        self.pointer_item_at(point)
            .filter(|item| item.enabled)
            .map(|item| item.id)
    }

    fn pointer_item_at(&self, point: [f32; 2]) -> Option<&Item> {
        for layer in self.layers.iter().rev() {
            if let Some(item) = self.items.iter().rev().find(|item| {
                item.layer == *layer
                    && self.document.nodes[item.node_index].kind.interactive()
                    && item.rect.contains(point)
                    && item.clip.contains(point)
            }) {
                return Some(item);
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
        let previous = self.hover;
        self.hover_position = point.filter(|point| point.iter().all(|value| value.is_finite()));
        self.refresh_hover();
        if self.hover != previous
            && let Some(id) = self.hover
        {
            self.emit_button_sound(id, |sounds| &sounds.hover);
        }
    }

    pub fn pointer_down(&mut self, pointer: u64, point: [f32; 2]) -> Option<Intent> {
        let hit = self.hit_test(point).and_then(|id| self.item(id)).copied();
        let panel = if hit.is_none_or(|item| {
            matches!(
                self.document.nodes[item.node_index].kind,
                Widget::Button { .. } | Widget::Toggle { .. } | Widget::Section { .. }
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
            button_point: hit
                .filter(|item| {
                    self.document
                        .button_fills(&self.document.nodes[item.node_index])
                        .is_some()
                })
                .map(|_| point),
            horizontal_span: hit.map_or([0.0; 2], |item| [item.rect.min[0], item.rect.max[0]]),
            choice: self
                .row_at(id, point)
                .map(|index| Press::new(index, point[1])),
            item_scroll: self.capture_item_scrollbar(id, point),
            panel: panel.map(|panel| self.capture_panel(panel, point)),
        };
        self.pointers.insert(pointer, capture);
        if capture.button_point.is_some() {
            self.invalidate_paint();
        }
        if let Some(item) = hit {
            self.change_focus(item.layer, id);
            self.focus_text_at(id, point[0]);
        }
        if let Some(scroll) = capture.item_scroll {
            self.drag_item_scrollbar(id, scroll, point[1]);
            return None;
        }
        self.slide_at(capture, point[0])
    }

    pub fn pointer_move(&mut self, pointer: u64, point: [f32; 2]) -> Option<Intent> {
        if !point.iter().all(|value| value.is_finite()) {
            return None;
        }
        let mut capture = *self.pointers.get(&pointer)?;
        let pressed = self.pressed_capture(capture);
        if let Some(position) = &mut capture.button_point {
            *position = point;
        }
        if let Some(scroll) = capture.item_scroll {
            self.drag_item_scrollbar(capture.widget, scroll, point[1]);
            return None;
        }
        if let Some(panel) = capture.panel.as_mut() {
            self.drag_panel(panel, point[1]);
            self.update_pointer_capture(pointer, capture, pressed);
            return None;
        }
        if capture.choice.is_some() {
            self.move_choice_capture(pointer, capture, point[1]);
            return None;
        }
        if capture.button_point.is_some() {
            self.update_pointer_capture(pointer, capture, pressed);
        }
        self.extend_text_at(capture.widget, point[0]);
        self.slide_at(capture, point[0])
    }

    pub fn pointer_up(&mut self, pointer: u64, point: [f32; 2]) -> Option<Intent> {
        let mut capture = self.take_capture(pointer)?;
        let id = capture.widget;
        if !point.iter().all(|value| value.is_finite()) {
            return None;
        }
        if let Some(scroll) = capture.item_scroll {
            self.drag_item_scrollbar(id, scroll, point[1]);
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
                || self.row_at(id, point) != Some(press.index)
            {
                return None;
            }
            let index = self.item(id)?.node_index;
            self.reveal_choice(index, press.index);
            return self.activation_intent(id);
        }
        self.extend_text_at(id, point[0]);
        if self.item_rows(id).is_some() {
            return None;
        }
        if self.hit_test(point) == Some(id)
            && let Some(intent) = self.activation_intent(id)
        {
            return Some(intent);
        }
        self.slide_at(capture, point[0])
    }

    pub fn pointer_cancel(&mut self, pointer: u64) {
        self.take_capture(pointer);
    }

    pub fn clear_pointers(&mut self) {
        if self
            .pointers
            .values()
            .any(|capture| capture.button_point.is_some())
        {
            self.invalidate_paint();
        }
        self.pointers.clear();
        self.pointer_hover(None);
    }

    fn update_pointer_capture(&mut self, pointer: u64, capture: PointerCapture, pressed: bool) {
        self.pointers.insert(pointer, capture);
        if self.pressed_capture(capture) != pressed {
            self.invalidate_paint();
        }
    }

    fn take_capture(&mut self, pointer: u64) -> Option<PointerCapture> {
        let capture = self.pointers.remove(&pointer)?;
        if capture.button_point.is_some() {
            self.invalidate_paint();
        }
        Some(capture)
    }

    fn pressed_capture(&self, capture: PointerCapture) -> bool {
        capture.button_point.is_some_and(|point| {
            capture.panel.is_none_or(|panel| !panel.drag.moved)
                && self.hit_test(point) == Some(capture.widget)
        })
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

    fn activation_intent(&mut self, id: WidgetId) -> Option<Intent> {
        let item = self.item(id).filter(|item| item.enabled)?;
        match self.document.nodes[item.node_index].kind {
            Widget::Button { ref intent } => {
                let intent = intent.clone();
                self.emit_button_sound(id, |sounds| &sounds.activate);
                Some(intent)
            }
            Widget::Section { .. } => {
                self.toggle_section(item.node_index);
                None
            }
            Widget::Toggle { setting } => Some(Intent::SetToggle {
                setting,
                checked: !self.toggle_value(setting),
            }),
            Widget::ChoiceList { setting, .. } => Some(Intent::SetSetting {
                setting,
                value: self.document.nodes[item.node_index].choices[self.choice_rows(id)?.active]
                    .value,
            }),
            Widget::ItemList { ref selection, .. } => {
                if let Some((selected, changed)) = self.lists.select_item(id) {
                    if selection.is_some() {
                        if let Some((_, pending)) = self
                            .item_selections
                            .iter_mut()
                            .find(|(widget, _)| *widget == id)
                        {
                            pending.clear();
                            pending.push_str(selected);
                        } else {
                            self.item_selections.push((id, selected.into()));
                        }
                    }
                    if changed {
                        self.invalidate_paint();
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn reflow(&mut self) {
        if let Some(viewport) = self.viewport {
            viewport.place(
                &self.document,
                &self.index,
                &self.layers,
                Visibility {
                    control_hints: self.control_hints,
                    sections: &self.sections,
                    runtime_hidden: &self.runtime_hidden,
                    script_flags: &self.script_flags,
                },
                &mut self.items,
                &mut self.scroll,
            );
        }
        for layer in &self.layers {
            if self
                .focus
                .get(layer)
                .is_none_or(|id| !self.available(*id, *layer))
            {
                self.focus.remove(layer);
                if let Some(id) = self.default_focus(*layer) {
                    self.focus.insert(*layer, id);
                }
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
        let configured = self
            .index
            .configs
            .get(&layer)
            .and_then(|config| config.focus);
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
        self.layers
            .iter()
            .rev()
            .copied()
            .find(|layer| self.focus.contains_key(layer) || self.policy(*layer).capture_navigation)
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
        if self.focus.insert(layer, id) != Some(id) {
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
