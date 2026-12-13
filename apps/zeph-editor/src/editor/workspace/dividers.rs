use std::ops::Range;

use eframe::egui;
use egui_dock::{Node, NodeIndex, SurfaceIndex, Tree};

use super::Panel;

mod release;

pub(super) const MIN_PANE: f32 = 95.0;
pub(super) const EXTRA_INTERACT: f32 = 8.0;

#[derive(Default)]
pub(super) struct Preferences {
    panels: Vec<Panel>,
    splits: Vec<Divider>,
}

struct Divider {
    index: NodeIndex,
    vertical: bool,
    first: Range<usize>,
    second: Range<usize>,
    fraction: f32,
    extent: f32,
}

impl Divider {
    fn constrained(&self, fraction: f32) -> f32 {
        if self.extent <= 0.0 || !self.extent.is_finite() {
            return fraction;
        }
        // Match egui_dock's separator limits, including panes shorter than two minima.
        let min = (MIN_PANE / self.extent).min(1.0);
        let max = 1.0 - min;
        fraction.clamp(min.min(max), max.max(min))
    }

    fn set(&self, tree: &mut Tree<Panel>, fraction: f32) {
        if let Node::Horizontal(split) | Node::Vertical(split) = &mut tree[self.index] {
            split.fraction = fraction;
        }
    }

    fn reset(&self, tree: &Tree<Panel>, ctx: &egui::Context) -> bool {
        if self.fraction != 0.5 || self.extent != 2.0 * MIN_PANE {
            return false;
        }
        // At exactly two minima a double-click and a passive clamp both produce 0.5.
        let clicked = ctx.interaction_snapshot(|i| i.clicked);
        let Some(response) = clicked.and_then(|id| ctx.read_response(id)) else {
            return false;
        };
        let rect = tree[self.index].rect().unwrap();
        response.double_clicked()
            && response.rect.center().distance(rect.center()) < 1.0
            && if self.vertical {
                response.rect.width() == rect.width()
            } else {
                response.rect.height() == rect.height()
            }
    }
}

impl Preferences {
    pub(super) fn apply(tree: &mut Tree<Panel>, ctx: &egui::Context, id: egui::Id) -> Self {
        // egui_dock keys a dragged tab by its pre-drop surface, node and tab index.
        let moved = ctx.drag_stopped_id().and_then(|drag| {
            let surface = id.with((SurfaceIndex::main(), "surface"));
            tree.iter().enumerate().find_map(|(i, node)| {
                let tabs = node.tabs()?;
                let leaf = surface.with((NodeIndex(i), "node"));
                tabs.iter()
                    .enumerate()
                    .find_map(|(j, tab)| (leaf.with((j, "tab")) == drag).then_some(*tab))
            })
        });
        Self::project(tree, moved)
    }

    fn project(tree: &mut Tree<Panel>, moved: Option<Panel>) -> Self {
        let before = Self::capture(tree, moved);
        for split in &before.splits {
            split.set(tree, split.constrained(split.fraction));
        }
        before
    }

    pub(super) fn restore(self, tree: &mut Tree<Panel>, ui: &egui::Ui, id: egui::Id) -> bool {
        let ctx = ui.ctx();
        let after = Self::capture(tree, None);
        let unchanged = self.panels == after.panels
            && self
                .splits
                .iter()
                .map(|s| (s.index, s.vertical))
                .eq(after.splits.iter().map(|s| (s.index, s.vertical)));
        let released = if unchanged {
            release::motion(ui, id, tree, &self, &after)
        } else {
            None
        };
        let mut repaint = false;
        for (i, old) in self.splits.iter().enumerate() {
            let displayed = old.constrained(old.fraction);
            let new = if unchanged {
                &after.splits[i]
            } else if let Some(new) = self.surviving_split(old, &after) {
                new
            } else {
                continue;
            };
            // egui_dock clamps after drawing even without input. Keep actual separator edits.
            if new.fraction == new.constrained(displayed) && !new.reset(tree, ctx) {
                if let Some((index, fraction)) = released
                    && index == new.index
                    && fraction != new.fraction
                {
                    new.set(tree, fraction);
                    repaint = true;
                    continue;
                }
                new.set(tree, old.fraction);
                repaint |= displayed != new.constrained(old.fraction);
            }
        }
        repaint
    }

    fn surviving_split<'a>(&self, old: &Divider, after: &'a Self) -> Option<&'a Divider> {
        // A drop can reuse a node index. Match stationary tabs on both sides.
        let overlaps = |a: Range<usize>, b: Range<usize>| {
            self.panels[a]
                .iter()
                .any(|panel| after.panels[b.clone()].contains(panel))
        };
        after.splits.iter().find(|new| {
            old.vertical == new.vertical
                && overlaps(old.first.clone(), new.first.clone())
                && overlaps(old.second.clone(), new.second.clone())
        })
    }

    fn capture(tree: &Tree<Panel>, moved: Option<Panel>) -> Self {
        let mut result = Self::default();
        if !tree.is_empty() {
            result.visit(tree, NodeIndex::root(), moved);
        }
        result
    }

    fn visit(&mut self, tree: &Tree<Panel>, index: NodeIndex, moved: Option<Panel>) {
        let (fraction, extent) = match &tree[index] {
            Node::Empty => return,
            Node::Leaf(leaf) => {
                self.panels
                    .extend(leaf.tabs.iter().copied().filter(|tab| Some(*tab) != moved));
                return;
            }
            Node::Horizontal(split) => (split.fraction, split.rect.width()),
            Node::Vertical(split) => (split.fraction, split.rect.height()),
        };
        let start = self.panels.len();
        self.visit(tree, index.left(), moved);
        let middle = self.panels.len();
        self.visit(tree, index.right(), moved);
        self.splits.push(Divider {
            index,
            vertical: tree[index].is_vertical(),
            first: start..middle,
            second: middle..self.panels.len(),
            fraction,
            extent,
        });
    }
}
