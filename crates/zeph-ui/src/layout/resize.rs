use crate::{Anchor, Layout, Node, Widget};

use super::{Rect, constrain, fit, preferred};

impl Node {
    pub fn overlay_resize_axes(&self) -> [bool; 2] {
        if matches!(self.kind, Widget::Section { .. }) {
            return [false; 2];
        }
        std::array::from_fn(|axis| {
            self.layout.anchor[axis] != Anchor::Stretch
                && self
                    .layout
                    .max_size
                    .is_none_or(|max| max[axis] > self.layout.min_size[axis])
        })
    }

    /// Resize a root or overlay child from the edge opposite its anchor.
    /// Center anchors use the trailing edge.
    pub fn resize_overlay(&self, slot: Rect, scale: f32, delta: [f32; 2]) -> (Layout, Rect) {
        let original = fit(self.layout, &self.kind, slot, scale);
        let current = original.size();
        let available = slot.size();
        let axes = self.overlay_resize_axes();
        let mut layout = self.layout;
        let mut size = self.layout.size.unwrap_or_else(|| {
            std::array::from_fn(|axis| {
                preferred(self.layout, &self.kind, axis)
                    .unwrap_or(current[axis] / scale)
                    .min(Layout::MAX_SIZE)
            })
        });
        let mut changed = false;
        for axis in 0..2 {
            if axes[axis] && delta[axis].is_finite() && delta[axis] != 0.0 {
                let movement = if layout.anchor[axis] == Anchor::End {
                    -delta[axis]
                } else {
                    delta[axis]
                };
                let requested = (current[axis] / scale + movement).clamp(1.0, Layout::MAX_SIZE);
                let fitted = constrain(
                    layout,
                    axis,
                    (requested * scale).min(available[axis]),
                    scale,
                );
                if fitted != current[axis] {
                    size[axis] = (fitted / scale).min(Layout::MAX_SIZE);
                    changed = true;
                }
            }
        }
        if !changed {
            return (layout, original);
        }
        layout.size = Some(size);
        let fitted = fit(layout, &self.kind, slot, scale);
        for axis in 0..2 {
            let shift = if layout.anchor[axis] == Anchor::End {
                original.max[axis] - fitted.max[axis]
            } else {
                original.min[axis] - fitted.min[axis]
            };
            if shift != 0.0 {
                layout.offset[axis] = (layout.offset[axis] + shift / scale)
                    .clamp(-Layout::MAX_OFFSET, Layout::MAX_OFFSET);
            }
        }
        (layout, fit(layout, &self.kind, slot, scale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_resize_keeps_one_stretched_axis_and_respects_limits() {
        let node = Node {
            layout: Layout {
                anchor: [Anchor::Stretch, Anchor::Center],
                size: Some([10.0, 40.0]),
                min_size: [0.0, 12.0],
                max_size: Some([400.0, 60.0]),
                ..Layout::default()
            },
            ..Node::default()
        };
        let slot = Rect {
            min: [8.0, 12.0],
            max: [408.0, 212.0],
        };
        let scale = 2.0;
        let original = fit(node.layout, &node.kind, slot, scale);
        assert_eq!(node.overlay_resize_axes(), [false, true]);
        assert_eq!(
            node.resize_overlay(slot, scale, [50.0, 0.0]),
            (node.layout, original)
        );
        let (larger, resized) = node.resize_overlay(slot, scale, [50.0, 100.0]);
        assert_eq!(larger.size, Some([10.0, 60.0]));
        assert_eq!(larger.anchor, node.layout.anchor);
        assert_eq!(resized.min, original.min);
        assert_eq!(resized.size(), [400.0, 120.0]);
        let (_, smaller) = node.resize_overlay(slot, scale, [50.0, -100.0]);
        assert_eq!(smaller.min, original.min);
        assert_eq!(smaller.size(), [400.0, 24.0]);
    }
}
