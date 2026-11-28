use std::collections::BTreeMap;

use zeph_gameplay::{GameplayItem, GameplayItems};

use crate::scroll::Drag;
use crate::{Choice, Document, Item, Node, PointerCapture, Rect, Setting, Ui, Widget, WidgetId};

pub const MAX_VISIBLE_ITEM_ROWS: u8 = 8;

pub type ChoiceRows<'a> = Rows<'a, Choice>;
pub type ItemRows<'a> = Rows<'a, GameplayItem>;

pub struct Rows<'a, T> {
    pub bounds: Rect,
    pub first: usize,
    pub total: usize,
    pub active: usize,
    pub selected: Option<usize>,
    pub visible: &'a [T],
    layout: Rect,
    slots: usize,
}

impl<T> Copy for Rows<'_, T> {}

impl<T> Clone for Rows<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Rows<'_, T> {
    pub(crate) fn layout_rect(&self) -> Rect {
        self.layout
    }

    pub fn row_height(&self) -> f32 {
        self.layout.size()[1] / self.slots as f32
    }

    pub fn row_bounds(self, slot: usize) -> Rect {
        let height = self.row_height();
        let top = self.layout.min[1];
        Rect {
            min: [self.layout.min[0], top + height * slot as f32],
            max: [self.layout.max[0], top + height * (slot + 1) as f32],
        }
    }

    pub(crate) fn at(self, point: [f32; 2]) -> Option<usize> {
        if !self.bounds.contains(point) {
            return None;
        }
        let slot = ((point[1] - self.layout.min[1]) / self.row_height()) as usize;
        let slot = slot.min(self.slots - 1);
        (slot < self.visible.len()).then_some(self.first + slot)
    }
}

#[derive(Default)]
struct Position {
    first: usize,
    active: usize,
    selected: Option<usize>,
    fraction: f32,
    observed_selection: Option<String>,
}

pub(crate) struct Lists {
    positions: BTreeMap<WidgetId, Position>,
    items: BTreeMap<WidgetId, GameplayItems>,
}

impl Lists {
    pub fn new(document: &Document) -> Self {
        Self {
            positions: document
                .nodes
                .iter()
                .filter_map(|node| match node.kind {
                    Widget::ChoiceList { .. } | Widget::ItemList { .. } => {
                        Some((node.id, Position::default()))
                    }
                    _ => None,
                })
                .collect(),
            items: document
                .nodes
                .iter()
                .filter_map(|node| {
                    matches!(node.kind, Widget::ItemList { .. })
                        .then(|| (node.id, GameplayItems::default()))
                })
                .collect(),
        }
    }

    pub fn view<'a>(&self, item: &Item, node: &'a Node) -> Option<ChoiceRows<'a>> {
        if !matches!(node.kind, Widget::ChoiceList { .. }) {
            return None;
        }
        let position = self.positions.get(&item.id)?;
        let bounds = item.rect.intersect(item.clip);
        if bounds.is_empty() {
            return None;
        }
        let count = node.choices.len().min(usize::from(row_limit(node)));
        Some(Rows {
            bounds,
            first: position.first,
            total: node.choices.len(),
            active: position.active,
            selected: position.selected,
            visible: &node.choices[position.first..position.first + count],
            layout: bounds,
            slots: count,
        })
    }

    pub fn item_view(&self, item: &Item, node: &Node) -> Option<ItemRows<'_>> {
        let entries = self.items.get(&item.id)?.as_slice();
        let position = self.positions.get(&item.id)?;
        let bounds = item.rect.intersect(item.clip);
        let slots = usize::from(row_limit(node));
        let end = (position.first + slots).min(entries.len());
        Some(Rows {
            bounds,
            first: position.first,
            total: entries.len(),
            active: position.active,
            selected: position.selected,
            visible: &entries[position.first..end],
            layout: item.rect,
            slots,
        })
    }

    pub fn data_item(&self, id: WidgetId, index: usize) -> Option<&GameplayItem> {
        self.items.get(&id)?.as_slice().get(index)
    }

    pub fn update_items(
        &mut self,
        node: &Node,
        incoming: &GameplayItems,
        selection: Option<&str>,
        pressed: Option<usize>,
    ) -> (bool, bool, Option<usize>) {
        let Some(current) = self.items.get_mut(&node.id) else {
            return (false, false, pressed);
        };
        let position = self.positions.get_mut(&node.id).expect("indexed item list");
        let next = incoming.as_slice();
        let lookup = |id: &str| next.iter().position(|item| item.id == id);
        let data_changed = current != incoming;
        let mut retained_press = pressed;
        if data_changed {
            let prior = current.as_slice();
            let retain = |index| {
                prior
                    .get(index)
                    .and_then(|item: &GameplayItem| lookup(&item.id))
            };
            position.first = retain(position.first)
                .unwrap_or(position.first)
                .min(next.len().saturating_sub(usize::from(row_limit(node))));
            position.active = retain(position.active)
                .unwrap_or(position.active)
                .min(next.len().saturating_sub(1));
            position.selected = position.selected.and_then(retain);
            retained_press = pressed.and_then(retain);
            position.fraction = 0.0;
            current.clone_from(incoming);
        }
        if !data_changed && position.observed_selection.as_deref() == selection {
            return (false, false, pressed);
        }
        position.observed_selection = selection.map(str::to_owned);
        let selected = selection.map_or(position.selected, lookup);
        let selection_changed = position.selected != selected;
        position.selected = selected;
        (data_changed, selection_changed, retained_press)
    }

    pub fn select_item(&mut self, id: WidgetId) -> Option<(&str, bool)> {
        let position = self.positions.get_mut(&id)?;
        let item = self.items.get(&id)?.as_slice().get(position.active)?;
        let changed = position.selected != Some(position.active);
        position.selected = Some(position.active);
        Some((&item.id, changed))
    }

    pub fn set_value(&mut self, document: &Document, setting: Setting, value: f32) -> bool {
        let mut changed = false;
        if self.positions.is_empty() {
            return false;
        }
        for node in &document.nodes {
            if matches!(node.kind, Widget::ChoiceList { setting: bound, .. } if bound == setting) {
                let position = self
                    .positions
                    .get_mut(&node.id)
                    .expect("indexed choice list");
                let selected = node.choices.iter().position(|choice| choice.value == value);
                if position.selected != selected {
                    position.selected = selected;
                    if let Some(selected) = selected {
                        position.reveal(
                            selected,
                            node.choices.len().min(usize::from(row_limit(node))),
                        );
                    }
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn reveal(&mut self, node: &Node, index: usize) -> bool {
        let total = self.count(node);
        let Some(position) = self.positions.get_mut(&node.id) else {
            return false;
        };
        if index >= total {
            return false;
        }
        let before = (position.first, position.active);
        position.reveal(index, total.min(usize::from(row_limit(node))));
        before != (position.first, position.active)
    }

    pub fn scroll(&mut self, node: &Node, rows: f32) -> bool {
        let total = self.count(node);
        let Some(position) = self.positions.get_mut(&node.id) else {
            return false;
        };
        let count = total.min(usize::from(row_limit(node)));
        let max_start = total - count;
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
        position.set_first(first, count)
    }

    pub(crate) fn jump(&mut self, node: &Node, first: usize) -> bool {
        let total = self.count(node);
        let count = total.min(usize::from(row_limit(node)));
        self.positions.get_mut(&node.id).is_some_and(|position| {
            position.fraction = 0.0;
            position.set_first(first.min(total - count), count)
        })
    }

    fn count(&self, node: &Node) -> usize {
        self.items
            .get(&node.id)
            .map_or(node.choices.len(), |items| items.as_slice().len())
    }
}

impl Ui {
    pub fn choice_rows(&self, id: WidgetId) -> Option<ChoiceRows<'_>> {
        let item = self.item(id)?;
        self.lists.view(item, &self.document.nodes[item.node_index])
    }

    pub fn item_rows(&self, id: WidgetId) -> Option<ItemRows<'_>> {
        let item = self.item(id)?;
        self.lists
            .item_view(item, &self.document.nodes[item.node_index])
            .filter(|rows| !rows.bounds.is_empty())
    }

    pub fn data_item(&self, id: WidgetId, index: usize) -> Option<&GameplayItem> {
        self.lists.data_item(id, index)
    }

    pub(crate) fn row_at(&self, id: WidgetId, point: [f32; 2]) -> Option<usize> {
        self.choice_rows(id)
            .and_then(|rows| rows.at(point))
            .or_else(|| {
                self.item_rows(id).and_then(|rows| {
                    if rows
                        .scrollbar(self.scale())
                        .is_some_and(|bar| bar.track.contains(point))
                    {
                        None
                    } else {
                        rows.at(point)
                    }
                })
            })
    }

    pub fn set_gameplay_items(
        &mut self,
        id: WidgetId,
        items: &GameplayItems,
        selection: Option<&str>,
    ) {
        let Some(&index) = self.index.ids.get(&id) else {
            return;
        };
        let press = self.pointers.iter().find_map(|(&pointer, capture)| {
            (capture.widget == id)
                .then_some(capture.choice)
                .flatten()
                .map(|press| (pointer, press.index))
        });
        let (data, selected, retained_press) = self.lists.update_items(
            &self.document.nodes[index],
            items,
            selection,
            press.map(|(_, index)| index),
        );
        if data {
            if items.as_slice().len() <= usize::from(row_limit(&self.document.nodes[index])) {
                self.pointers
                    .retain(|_, capture| capture.widget != id || capture.item_scroll.is_none());
            }
            if let Some((pointer, _)) = press {
                if let Some(index) = retained_press {
                    self.pointers
                        .get_mut(&pointer)
                        .unwrap()
                        .choice
                        .as_mut()
                        .unwrap()
                        .index = index;
                } else {
                    self.pointers.remove(&pointer);
                }
            }
            if self.focus() == Some(id) {
                self.reveal_active_item(id);
            }
        }
        if data || selected {
            self.invalidate_paint();
        }
    }

    pub(super) fn reveal_active_item(&mut self, id: WidgetId) {
        let Some(index) = self
            .lists
            .positions
            .get(&id)
            .filter(|_| self.lists.items.contains_key(&id))
            .map(|position| position.active)
        else {
            return;
        };
        self.reveal_choice(self.index.ids[&id], index);
    }

    pub fn scroll_choices(&mut self, point: [f32; 2], rows: f32) -> bool {
        let Some(item) = self.hit_test(point).and_then(|id| self.item(id)).copied() else {
            return false;
        };
        let can_scroll = match self.document.nodes[item.node_index].kind {
            Widget::ChoiceList { .. } => true,
            Widget::ItemList { rows, .. } => self
                .item_rows(item.id)
                .is_some_and(|list| list.total > usize::from(rows)),
            _ => false,
        };
        if !can_scroll {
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
        let height = self
            .choice_rows(id)
            .map(|rows| rows.row_height())
            .or_else(|| self.item_rows(id).map(|rows| rows.row_height()));
        let Some((height, index)) = height.zip(self.item(id).map(|item| item.node_index)) else {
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
    fn set_first(&mut self, first: usize, count: usize) -> bool {
        if count == 0 || first == self.first {
            return false;
        }
        self.first = first;
        self.active = self.active.clamp(first, first + count - 1);
        true
    }

    fn reveal(&mut self, index: usize, count: usize) {
        self.active = index;
        self.first = self.first.clamp((index + 1).saturating_sub(count), index);
    }
}

fn row_limit(node: &Node) -> u8 {
    match node.kind {
        Widget::ChoiceList { rows, .. } | Widget::ItemList { rows, .. } => rows,
        _ => unreachable!("initialized only for list widgets"),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Direction;

    #[test]
    fn gameplay_items_virtualize_and_keep_named_cursor_across_refresh() -> anyhow::Result<()> {
        let document = Document::from_json(br#"{"schema_version":3,"startup_layer":"inventory", "layers":[{"layer":"inventory","focus":1}], "nodes":[{"id":1,"layer":"inventory","kind":{"type":"item_list","rows":4,"variable":"inventory","selection":"selected"}}]}"#)?;
        let mut ui = Ui::new(document)?;
        ui.set_layer(crate::Layer::named("inventory")?);
        ui.layout([640.0, 480.0], 1.0, [0.0; 4])?;
        let entries = (0..4096)
            .map(|i| GameplayItem {
                id: format!("item-{i}"),
                label: format!("Item {i}"),
            })
            .collect::<Vec<_>>();
        let items = GameplayItems::try_from(entries.clone()).map_err(anyhow::Error::msg)?;
        ui.set_gameplay_items(1, &items, Some(""));
        assert_eq!(ui.item_rows(1).unwrap().visible.len(), 4);
        let point = ui.item_rows(1).unwrap().row_bounds(0).center();
        ui.pointer_down(5, point);
        assert!(ui.scroll_choices(point, 100.0));
        assert_eq!(ui.item_rows(1).unwrap().first, 100);
        ui.navigate(Direction::Down);
        ui.activate();
        assert_eq!(ui.item_selections.pop(), Some((1, "item-101".into())));
        assert!(ui.captures(5));
        let reordered =
            GameplayItems::try_from(entries[20..].to_vec()).map_err(anyhow::Error::msg)?;
        ui.set_gameplay_items(1, &reordered, Some("item-101"));
        assert!(!ui.captures(5));
        ui.pointer_up(5, point);
        assert!(ui.item_selections.is_empty());
        let view = ui.item_rows(1).unwrap();
        assert_eq!((view.first, view.active, view.selected), (80, 81, Some(81)));
        assert_eq!(view.visible[0].id, "item-100");
        assert_eq!(view.visible[1].id, "item-101");

        ui.pointer_down(7, point);
        let mut relabeled = reordered.as_slice().to_vec();
        relabeled[80].label = "Renamed".into();
        let relabeled = GameplayItems::try_from(relabeled).map_err(anyhow::Error::msg)?;
        ui.set_gameplay_items(1, &relabeled, Some("item-101"));
        assert!(ui.captures(7));
        ui.pointer_up(7, point);
        assert_eq!(ui.item_selections.pop(), Some((1, "item-100".into())));
        ui.navigate(Direction::Down);

        let mut relocated = reordered.as_slice().to_vec();
        let active = relocated.remove(81);
        relocated.push(active);
        let relocated = GameplayItems::try_from(relocated).map_err(anyhow::Error::msg)?;
        ui.set_gameplay_items(1, &relocated, Some("item-101"));
        let view = ui.item_rows(1).unwrap();
        assert_eq!(view.first, view.total - 4);
        assert_eq!(view.visible[3].id, "item-101");

        ui.set_gameplay_items(1, &GameplayItems::default(), Some("item-101"));
        let empty = ui.item_rows(1).unwrap();
        assert_eq!(
            (empty.total, empty.selected, empty.visible.len()),
            (0, None, 0)
        );
        assert!(!ui.scroll_choices(point, 2.0));
        ui.pointer_down(6, point);
        ui.pointer_up(6, point);
        ui.activate();
        assert!(ui.item_selections.is_empty());
        Ok(())
    }
}
