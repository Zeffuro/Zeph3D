use std::collections::BTreeMap;

use crate::scroll::Drag;
use crate::{Choice, Document, Item, Node, PointerCapture, Rect, Setting, Ui, Widget, WidgetId};

#[derive(Clone, Copy)]
pub struct ChoiceRows<'a> {
    pub bounds: Rect,
    pub first: usize,
    pub total: usize,
    pub active: usize,
    pub selected: Option<usize>,
    pub visible: &'a [Choice],
}

impl ChoiceRows<'_> {
    pub fn row_height(self) -> f32 {
        self.bounds.size()[1] / self.visible.len() as f32
    }

    pub fn row_bounds(self, slot: usize) -> Rect {
        let height = self.row_height();
        let top = self.bounds.min[1];
        Rect {
            min: [self.bounds.min[0], top + height * slot as f32],
            max: [self.bounds.max[0], top + height * (slot + 1) as f32],
        }
    }

    pub(crate) fn at(self, point: [f32; 2]) -> Option<usize> {
        if !self.bounds.contains(point) {
            return None;
        }
        let slot = ((point[1] - self.bounds.min[1]) / self.row_height()) as usize;
        Some(self.first + slot.min(self.visible.len() - 1))
    }
}

#[derive(Default)]
struct Position {
    first: usize,
    active: usize,
    selected: Option<usize>,
    fraction: f32,
}

pub(crate) struct Lists(BTreeMap<WidgetId, Position>);

impl Lists {
    pub fn new(document: &Document) -> Self {
        Self(
            document
                .nodes
                .iter()
                .filter_map(|node| match node.kind {
                    Widget::ChoiceList { .. } => Some((node.id, Position::default())),
                    _ => None,
                })
                .collect(),
        )
    }

    pub fn view<'a>(&self, item: &Item, node: &'a Node) -> Option<ChoiceRows<'a>> {
        let position = self.0.get(&item.id)?;
        let bounds = item.rect.intersect(item.clip);
        if bounds.is_empty() {
            return None;
        }
        let count = visible_count(node);
        Some(ChoiceRows {
            bounds,
            first: position.first,
            total: node.choices.len(),
            active: position.active,
            selected: position.selected,
            visible: &node.choices[position.first..position.first + count],
        })
    }

    pub fn set_value(&mut self, document: &Document, setting: Setting, value: f32) -> bool {
        let mut changed = false;
        if self.0.is_empty() {
            return false;
        }
        for node in &document.nodes {
            if matches!(node.kind, Widget::ChoiceList { setting: bound, .. } if bound == setting) {
                let position = self.0.get_mut(&node.id).expect("indexed choice list");
                let selected = node.choices.iter().position(|choice| choice.value == value);
                if position.selected != selected {
                    position.selected = selected;
                    if let Some(selected) = selected {
                        position.reveal(selected, visible_count(node));
                    }
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn reveal(&mut self, node: &Node, index: usize) -> bool {
        let Some(position) = self.0.get_mut(&node.id) else {
            return false;
        };
        if index == position.active || index >= node.choices.len() {
            return false;
        }
        position.reveal(index, visible_count(node));
        true
    }

    pub fn scroll(&mut self, node: &Node, rows: f32) -> bool {
        let Some(position) = self.0.get_mut(&node.id) else {
            return false;
        };
        let count = visible_count(node);
        let max_start = node.choices.len() - count;
        if max_start == 0 {
            return false;
        }
        let offset = position.fraction + rows;
        let whole = offset.trunc();
        position.fraction = offset - whole;
        let first = position
            .first
            .saturating_add_signed(whole as isize)
            .min(max_start);
        if first == position.first {
            return false;
        }
        position.first = first;
        position.active = position.active.clamp(first, first + count - 1);
        true
    }
}

impl Ui {
    pub fn choice_rows(&self, id: WidgetId) -> Option<ChoiceRows<'_>> {
        let item = self.item(id)?;
        self.lists.view(item, &self.document.nodes[item.node_index])
    }

    pub fn scroll_choices(&mut self, point: [f32; 2], rows: f32) -> bool {
        let Some(item) = self.hit_test(point).and_then(|id| self.item(id)).copied() else {
            return false;
        };
        if !matches!(
            self.document.nodes[item.node_index].kind,
            Widget::ChoiceList { .. }
        ) {
            return false;
        }
        self.scroll_choice_rows(item.node_index, rows);
        true
    }

    pub(super) fn reveal_choice(&mut self, node_index: usize, active: usize) {
        if self.lists.reveal(&self.document.nodes[node_index], active) {
            self.invalidate_paint();
        }
    }

    pub(super) fn move_choice_capture(
        &mut self,
        pointer: u64,
        mut capture: PointerCapture,
        y: f32,
    ) {
        if let Some(press) = capture.choice.as_mut() {
            self.drag_choice(capture.widget, press, y);
            self.pointers.insert(pointer, capture);
        }
    }

    pub(super) fn drag_choice(&mut self, id: WidgetId, press: &mut Press, y: f32) {
        let Some((height, index)) = self
            .choice_rows(id)
            .zip(self.item(id))
            .map(|(rows, item)| (rows.row_height(), item.node_index))
        else {
            return;
        };
        let delta = press.drag.motion(y, 6.0 * self.scale());
        self.scroll_choice_rows(index, delta / height);
    }

    fn scroll_choice_rows(&mut self, node_index: usize, rows: f32) {
        if rows != 0.0
            && rows.is_finite()
            && self.lists.scroll(&self.document.nodes[node_index], rows)
        {
            self.invalidate_paint();
        }
    }
}

impl Position {
    fn reveal(&mut self, index: usize, count: usize) {
        self.active = index;
        self.first = self.first.clamp((index + 1).saturating_sub(count), index);
    }
}

fn visible_count(node: &Node) -> usize {
    let Widget::ChoiceList { rows, .. } = node.kind else {
        unreachable!("initialized only for choice lists");
    };
    node.choices.len().min(usize::from(rows))
}

#[derive(Clone, Copy)]
pub(crate) struct Press {
    pub index: usize,
    pub drag: Drag,
}

impl Press {
    pub fn new(index: usize, y: f32) -> Self {
        Self {
            index,
            drag: Drag::new(y),
        }
    }
}
