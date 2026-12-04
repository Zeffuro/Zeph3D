use anyhow::{Result, ensure};

use crate::document::Index;
use crate::scroll::{Panels, Region};
use crate::sections::{Sections, header_height};
use crate::{Anchor, Document, Flow, Layer, Layout, Node, ToggleSetting, Widget, WidgetId};

mod resize;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Rect {
    pub fn contains(self, point: [f32; 2]) -> bool {
        (0..2).all(|axis| self.min[axis] <= point[axis] && point[axis] < self.max[axis])
    }

    pub fn intersect(self, other: Self) -> Self {
        let min = std::array::from_fn(|axis| self.min[axis].max(other.min[axis]));
        let max = std::array::from_fn(|axis| self.max[axis].min(other.max[axis]).max(min[axis]));
        Self { min, max }
    }

    pub fn is_empty(self) -> bool {
        (0..2).any(|axis| self.min[axis] >= self.max[axis])
    }

    pub fn size(self) -> [f32; 2] {
        std::array::from_fn(|axis| self.max[axis] - self.min[axis])
    }

    pub(crate) fn center(self) -> [f32; 2] {
        std::array::from_fn(|axis| f32::midpoint(self.min[axis], self.max[axis]))
    }

    fn inset(self, [left, top, right, bottom]: [f32; 4]) -> Self {
        let min = [
            (self.min[0] + left).min(self.max[0]),
            (self.min[1] + top).min(self.max[1]),
        ];
        let max = [
            (self.max[0] - right).max(min[0]),
            (self.max[1] - bottom).max(min[1]),
        ];
        Self { min, max }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub id: WidgetId,
    pub node_index: usize,
    pub layer: Layer,
    /// The area available to the widget before applying its anchors, size and offset.
    pub slot: Rect,
    pub rect: Rect,
    pub clip: Rect,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Viewport {
    pub scale: f32,
    safe_area: Rect,
}

#[derive(Clone, Copy)]
pub(crate) struct Visibility<'a> {
    pub control_hints: bool,
    pub sections: &'a Sections,
    pub runtime_hidden: &'a [WidgetId],
    pub script_flags: &'a std::collections::BTreeMap<WidgetId, (bool, bool)>,
}

impl Visibility<'_> {
    fn hidden(&self, node: &Node) -> bool {
        node.hidden
            || self
                .script_flags
                .get(&node.id)
                .is_some_and(|&(hidden, _)| hidden)
            || matches!(node.visible_if, Some(ToggleSetting::ControlHints) if !self.control_hints)
            || (self.sections.preview.is_none()
                && self.runtime_hidden.binary_search(&node.id).is_ok())
    }

    fn disabled(&self, node: &Node) -> bool {
        node.disabled
            || self
                .script_flags
                .get(&node.id)
                .is_some_and(|&(_, disabled)| disabled)
    }
}

impl Viewport {
    pub const MAX_SCALE: f32 = 16.0;

    pub fn new(extent: [f32; 2], scale: f32, insets: [f32; 4]) -> Result<Self> {
        ensure!(
            scale > 0.0 && scale <= Self::MAX_SCALE,
            "invalid UI layout scale"
        );
        ensure!(
            extent
                .into_iter()
                .chain(insets)
                .all(|value| (0.0..=16_777_216.0).contains(&value)),
            "invalid UI viewport extent or inset"
        );
        Ok(Self {
            scale,
            safe_area: Rect {
                min: [0.0; 2],
                max: extent,
            }
            .inset(insets),
        })
    }

    pub fn place(
        self,
        document: &Document,
        index: &Index,
        layers: &[Layer],
        visibility: Visibility<'_>,
        items: &mut Vec<Item>,
        scroll: &mut Panels,
    ) {
        items.clear();
        scroll.reset_layout();
        let mut pass = LayoutPass {
            scale: self.scale,
            document,
            index,
            visibility,
            items,
            scroll,
        };
        let region = Region {
            clip: self.safe_area,
            navigation: self.safe_area,
        };
        for layer in layers {
            for root in index.roots.get(layer).into_iter().flatten() {
                pass.place(*root, self.safe_area, region, true);
            }
        }
    }
}

struct LayoutPass<'a> {
    scale: f32,
    document: &'a Document,
    index: &'a Index,
    visibility: Visibility<'a>,
    items: &'a mut Vec<Item>,
    scroll: &'a mut Panels,
}

impl LayoutPass<'_> {
    fn place(&mut self, node_index: usize, slot: Rect, region: Region, parent_enabled: bool) {
        let node = &self.document.nodes[node_index];
        if self.visibility.hidden(node) || region.navigation.is_empty() {
            return;
        }
        let is_section = matches!(node.kind, Widget::Section { .. });
        let rect = if is_section {
            let (layout, height) = self.vertical_section(node_index);
            fit_preferred(
                layout,
                [preferred(layout, &node.kind, 0), Some(height)],
                slot,
                self.scale,
            )
        } else {
            fit(node.layout, &node.kind, slot, self.scale)
        };
        let mut header = rect;
        if is_section {
            header.max[1] = (rect.min[1] + header_height(node) * self.scale).min(rect.max[1]);
        }
        let enabled = parent_enabled && !self.visibility.disabled(node);
        let item = Item {
            id: node.id,
            node_index,
            layer: self.index.layers[node_index],
            slot,
            rect: header,
            clip: region.clip,
            enabled,
        };
        if !region.clip.intersect(header).is_empty() {
            self.items.push(item);
        } else if enabled
            && node.kind.interactive()
            && !region.navigation.intersect(header).is_empty()
        {
            self.scroll.offscreen.push(Item {
                clip: region.navigation,
                ..item
            });
        }
        if is_section && !self.visibility.sections.is_open(node_index, node) {
            return;
        }
        let body = if is_section {
            Rect {
                min: [rect.min[0], header.max[1]],
                ..rect
            }
        } else {
            rect
        };
        let child_region = if is_section || (node.layout.clip && !node.layout.scroll_y) {
            region.clip_to(body)
        } else {
            region
        };
        let content = body.inset(node.layout.padding.map(|value| value * self.scale));
        let children = &self.index.children[node_index];
        let gap = node.layout.gap * self.scale;
        match node.layout.flow {
            Flow::Overlay => {
                for child in children {
                    self.place(*child, content, child_region, enabled);
                }
            }
            Flow::Row | Flow::Column => {
                self.linear(node_index, gap, content, child_region, enabled);
            }
            Flow::Grid => {
                let [width, height] = content.size();
                let column_gap = node.layout.column_gap.unwrap_or(node.layout.gap) * self.scale;
                let row_gap = node.layout.row_gap.unwrap_or(node.layout.gap) * self.scale;
                let columns = node.layout.min_cell_width.map_or_else(
                    || usize::from(node.layout.columns),
                    |minimum| responsive_columns(width, minimum * self.scale, column_gap),
                );
                let visibility = self.visibility;
                let visible = || {
                    children
                        .iter()
                        .filter(|child| !visibility.hidden(&self.document.nodes[**child]))
                };
                let rows = visible().count().div_ceil(columns);
                if rows == 0 {
                    return;
                }
                let responsive = node.layout.min_cell_width.is_some();
                let column_gap = grid_gap(
                    width,
                    columns,
                    column_gap,
                    responsive || node.layout.column_gap.is_some(),
                );
                let row_gap = grid_gap(
                    height,
                    rows,
                    row_gap,
                    responsive || node.layout.row_gap.is_some(),
                );
                let x = cell_extent(width, columns, column_gap);
                let y = cell_extent(height, rows, row_gap);
                for (offset, child) in visible().enumerate() {
                    let min = [
                        content.min[0] + (offset % columns) as f32 * (x + column_gap),
                        content.min[1] + (offset / columns) as f32 * (y + row_gap),
                    ];
                    let slot = Rect {
                        min,
                        max: [min[0] + x, min[1] + y],
                    };
                    self.place(*child, slot, child_region, enabled);
                }
            }
        }
    }

    fn vertical_section(&self, index: usize) -> (Layout, f32) {
        let node = &self.document.nodes[index];
        let mut layout = node.layout;
        if layout.anchor[1] == Anchor::Stretch {
            layout.anchor[1] = Anchor::Start;
        }
        let header = header_height(node);
        if !self.visibility.sections.is_open(index, node) {
            layout.min_size[1] = 0.0;
            return (layout, header);
        }
        let mut height = header + layout.padding[1] + layout.padding[3];
        let mut count = 0;
        for &child in &self.index.children[index] {
            if self.visibility.hidden(&self.document.nodes[child]) {
                continue;
            }
            let (child_layout, size) = self.linear_size(child, 1);
            height += constrain(child_layout, 1, size.unwrap_or(0.0), 1.0);
            count += 1_usize;
        }
        height += layout.gap * count.saturating_sub(1) as f32;
        (layout, height.max(layout.size.map_or(0.0, |size| size[1])))
    }

    fn linear_size(&self, index: usize, axis: usize) -> (Layout, Option<f32>) {
        let node = &self.document.nodes[index];
        if axis == 1 && matches!(node.kind, Widget::Section { .. }) {
            let (layout, height) = self.vertical_section(index);
            return (layout, Some(height));
        }
        (node.layout, preferred(node.layout, &node.kind, axis))
    }

    fn linear(
        &mut self,
        node_index: usize,
        gap: f32,
        content: Rect,
        region: Region,
        enabled: bool,
    ) {
        let panel = &self.document.nodes[node_index];
        let children = &self.index.children[node_index];
        let axis = usize::from(panel.layout.flow == Flow::Column);
        let visibility = self.visibility;
        let visible = || {
            children
                .iter()
                .filter(|child| !visibility.hidden(&self.document.nodes[**child]))
        };
        let mut fixed = 0.0;
        let mut flexible = 0;
        let mut count = 0;
        for child in visible() {
            let (layout, size) = self.linear_size(*child, axis);
            fixed += constrain(layout, axis, size.unwrap_or(0.0) * self.scale, self.scale);
            if size.is_none() {
                flexible += 1;
            }
            count += 1_usize;
        }
        let free = content.size()[axis] - fixed - gap * count.saturating_sub(1) as f32;
        let share = free.max(0.0) / flexible.max(1) as f32;
        let (region, content, shift) = if panel.layout.scroll_y {
            self.scroll.place(
                node_index,
                region,
                content,
                (-free).max(0.0),
                self.scale,
                enabled,
            )
        } else {
            (region, content, 0.0)
        };
        let mut position = content.min[axis] - shift;
        for child in visible() {
            let (layout, size) = self.linear_size(*child, axis);
            let size = size.map_or(share + layout.min_size[axis] * self.scale, |value| {
                value * self.scale
            });
            let size = constrain(layout, axis, size, self.scale);
            let mut slot = content;
            slot.min[axis] = position;
            slot.max[axis] = position + size;
            position += size + gap;
            self.place(*child, slot, region, enabled);
        }
    }
}

fn fit(layout: Layout, kind: &Widget, slot: Rect, scale: f32) -> Rect {
    fit_preferred(
        layout,
        std::array::from_fn(|axis| preferred(layout, kind, axis)),
        slot,
        scale,
    )
}

fn fit_preferred(layout: Layout, preferred: [Option<f32>; 2], slot: Rect, scale: f32) -> Rect {
    let available = slot.size();
    let size: [f32; 2] = std::array::from_fn(|axis| {
        let preferred = preferred[axis].map_or(available[axis], |v| v * scale);
        constrain(layout, axis, preferred.min(available[axis]), scale)
    });
    let min = std::array::from_fn(|axis| {
        let excess = available[axis] - size[axis];
        slot.min[axis]
            + layout.offset[axis] * scale
            + match layout.anchor[axis] {
                Anchor::Center => excess * 0.5,
                Anchor::End => excess,
                Anchor::Start | Anchor::Stretch => 0.0,
            }
    });
    Rect {
        min,
        max: std::array::from_fn(|axis| min[axis] + size[axis]),
    }
}

fn constrain(layout: Layout, axis: usize, value: f32, scale: f32) -> f32 {
    let min = layout.min_size[axis] * scale;
    let max = layout
        .max_size
        .map_or(f32::INFINITY, |size| size[axis] * scale);
    value.clamp(min, max)
}

fn preferred(layout: Layout, kind: &Widget, axis: usize) -> Option<f32> {
    if layout.anchor[axis] == Anchor::Stretch {
        return None;
    }
    let standard = match *kind {
        Widget::Panel => None,
        Widget::Section { .. } => Some([280.0, 36.0]),
        Widget::Label => Some([240.0, 24.0]),
        Widget::ShapedLabel { .. } => Some([240.0, 64.0]),
        Widget::Image => Some([128.0, 96.0]),
        Widget::ProgressBar { .. } => Some([240.0, 20.0]),
        Widget::ChoiceList { rows, .. } | Widget::ItemList { rows, .. } => {
            Some([208.0, f32::from(rows) * 28.0])
        }
        Widget::Button { .. }
        | Widget::Slider { .. }
        | Widget::Toggle { .. }
        | Widget::TextEntry => Some([208.0, 36.0]),
    };
    layout.size.or(standard).map(|size| size[axis])
}

fn cell_extent(total: f32, count: usize, gap: f32) -> f32 {
    (total - gap * count.saturating_sub(1) as f32).max(0.0) / count as f32
}

fn responsive_columns(width: f32, minimum: f32, gap: f32) -> usize {
    let gap = f64::from(gap);
    ((f64::from(width) + gap) / (f64::from(minimum) + gap))
        .floor()
        .clamp(1.0, f64::from(Layout::MAX_GRID_COLUMNS)) as usize
}

fn grid_gap(extent: f32, count: usize, gap: f32, constrain: bool) -> f32 {
    if constrain && count > 1 {
        gap.min(extent / (count - 1) as f32)
    } else {
        gap
    }
}
