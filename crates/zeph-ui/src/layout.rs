use anyhow::{Result, ensure};

use crate::document::Index;
use crate::scroll::{Panels, Region};
use crate::{Anchor, Document, Flow, Layer, Node, ToggleSetting, Widget, WidgetId};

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
    pub rect: Rect,
    pub clip: Rect,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Viewport {
    pub scale: f32,
    safe_area: Rect,
}

impl Viewport {
    pub fn new(extent: [f32; 2], scale: f32, insets: [f32; 4]) -> Result<Self> {
        ensure!(scale > 0.0 && scale <= 16.0, "invalid UI layout scale");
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
        control_hints: bool,
        items: &mut Vec<Item>,
        scroll: &mut Panels,
    ) {
        items.clear();
        scroll.reset_layout();
        let mut pass = LayoutPass {
            scale: self.scale,
            document,
            index,
            control_hints,
            items,
            scroll,
        };
        let region = Region {
            clip: self.safe_area,
            navigation: self.safe_area,
        };
        for layer in layers {
            for root in &index.roots[layer.index()] {
                pass.place(*root, self.safe_area, region, true);
            }
        }
    }
}

struct LayoutPass<'a> {
    scale: f32,
    document: &'a Document,
    index: &'a Index,
    control_hints: bool,
    items: &'a mut Vec<Item>,
    scroll: &'a mut Panels,
}

impl LayoutPass<'_> {
    fn place(&mut self, node_index: usize, slot: Rect, region: Region, parent_enabled: bool) {
        let node = &self.document.nodes[node_index];
        if hidden(node, self.control_hints) || region.navigation.is_empty() {
            return;
        }
        let rect = self.fit(node, slot);
        let enabled = parent_enabled && !node.disabled;
        let item = Item {
            id: node.id,
            node_index,
            layer: self.index.layers[node_index],
            rect,
            clip: region.clip,
            enabled,
        };
        if !region.clip.intersect(rect).is_empty() {
            self.items.push(item);
        } else if enabled
            && node.kind.interactive()
            && !region.navigation.intersect(rect).is_empty()
        {
            self.scroll.offscreen.push(Item {
                clip: region.navigation,
                ..item
            });
        }
        let child_region = if node.layout.clip && !node.layout.scroll_y {
            region.clip_to(rect)
        } else {
            region
        };
        let content = rect.inset(node.layout.padding.map(|value| value * self.scale));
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
                let columns = usize::from(node.layout.columns);
                let control_hints = self.control_hints;
                let visible = || {
                    children
                        .iter()
                        .filter(|child| !hidden(&self.document.nodes[**child], control_hints))
                };
                let rows = visible().count().div_ceil(columns);
                if rows == 0 {
                    return;
                }
                let size = content.size();
                let x = cell_extent(size[0], columns, gap);
                let y = cell_extent(size[1], rows, gap);
                for (offset, child) in visible().enumerate() {
                    let min = [
                        content.min[0] + (offset % columns) as f32 * (x + gap),
                        content.min[1] + (offset / columns) as f32 * (y + gap),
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

    fn fit(&self, node: &Node, slot: Rect) -> Rect {
        let available = slot.size();
        let size: [f32; 2] = std::array::from_fn(|axis| {
            let preferred =
                preferred(node, axis).map_or(available[axis], |value| value * self.scale);
            self.constrain(node, axis, preferred.min(available[axis]))
        });
        let min = std::array::from_fn(|axis| {
            let excess = available[axis] - size[axis];
            slot.min[axis]
                + match node.layout.anchor[axis] {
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

    fn constrain(&self, node: &Node, axis: usize, value: f32) -> f32 {
        let min = node.layout.min_size[axis] * self.scale;
        let max = node
            .layout
            .max_size
            .map_or(f32::INFINITY, |size| size[axis] * self.scale);
        value.clamp(min, max)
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
        let control_hints = self.control_hints;
        let visible = || {
            children
                .iter()
                .filter(|child| !hidden(&self.document.nodes[**child], control_hints))
        };
        let mut fixed = 0.0;
        let mut flexible = 0;
        let mut count = 0;
        for child in visible() {
            let node = &self.document.nodes[*child];
            if let Some(size) = preferred(node, axis) {
                fixed += self.constrain(node, axis, size * self.scale);
            } else {
                fixed += node.layout.min_size[axis] * self.scale;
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
            let node = &self.document.nodes[*child];
            let size = preferred(node, axis)
                .map_or(share + node.layout.min_size[axis] * self.scale, |value| {
                    value * self.scale
                });
            let size = self.constrain(node, axis, size);
            let mut slot = content;
            slot.min[axis] = position;
            slot.max[axis] = position + size;
            position += size + gap;
            self.place(*child, slot, region, enabled);
        }
    }
}

fn preferred(node: &Node, axis: usize) -> Option<f32> {
    if node.layout.anchor[axis] == Anchor::Stretch {
        return None;
    }
    let standard = match node.kind {
        Widget::Panel => None,
        Widget::Label => Some([240.0, 24.0]),
        Widget::ShapedLabel { .. } => Some([240.0, 64.0]),
        Widget::Image => Some([128.0, 96.0]),
        Widget::ChoiceList { rows, .. } => Some([208.0, f32::from(rows) * 28.0]),
        Widget::Button { .. }
        | Widget::Slider { .. }
        | Widget::Toggle { .. }
        | Widget::TextEntry => Some([208.0, 36.0]),
    };
    node.layout.size.or(standard).map(|size| size[axis])
}

fn hidden(node: &Node, control_hints: bool) -> bool {
    node.hidden || matches!(node.visible_if, Some(ToggleSetting::ControlHints) if !control_hints)
}

fn cell_extent(total: f32, count: usize, gap: f32) -> f32 {
    (total - gap * count.saturating_sub(1) as f32).max(0.0) / count as f32
}
