use crate::{
    ItemRows, Rect, Ui, WidgetId,
    scroll::{BAR_WIDTH, thumb_rect},
};

pub struct ItemScrollbar {
    pub track: Rect,
    pub thumb: Rect,
    pub clip: Rect,
    maximum: usize,
}

impl ItemRows<'_> {
    pub fn scrollbar(self, scale: f32) -> Option<ItemScrollbar> {
        let page = self.visible.len();
        let maximum = self.total.checked_sub(page)?;
        if page == 0 || maximum == 0 {
            return None;
        }
        let layout = self.layout_rect();
        let width = (BAR_WIDTH * scale).min(layout.size()[0] * 0.5);
        let track = Rect {
            min: [layout.max[0] - width, layout.min[1]],
            max: layout.max,
        };
        let thumb = thumb_rect(track, page as f32, maximum as f32, self.first as f32, scale);
        Some(ItemScrollbar {
            track,
            thumb,
            clip: self.bounds,
            maximum,
        })
    }

    pub fn content_row_bounds(self, slot: usize, scale: f32) -> Rect {
        let mut row = self.row_bounds(slot);
        if let Some(bar) = self.scrollbar(scale) {
            row.max[0] = bar.track.min[0];
        }
        row
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Capture {
    grip: f32,
}

impl Ui {
    pub(super) fn capture_item_scrollbar(&self, id: WidgetId, point: [f32; 2]) -> Option<Capture> {
        let bar = self.item_rows(id)?.scrollbar(self.scale())?;
        if !bar.track.intersect(bar.clip).contains(point)
            || bar.thumb.size()[1] >= bar.track.size()[1]
        {
            return None;
        }
        let grip = if bar.thumb.contains(point) {
            point[1] - bar.thumb.min[1]
        } else {
            bar.thumb.size()[1] * 0.5
        };
        Some(Capture { grip })
    }

    pub(super) fn drag_item_scrollbar(&mut self, id: WidgetId, capture: Capture, y: f32) {
        let Some(bar) = self
            .item_rows(id)
            .and_then(|rows| rows.scrollbar(self.scale()))
        else {
            return;
        };
        let travel = bar.track.size()[1] - bar.thumb.size()[1];
        if travel <= 0.0 {
            return;
        }
        let grip = capture.grip.min(bar.thumb.size()[1]);
        let fraction = ((y - bar.track.min[1] - grip) / travel).clamp(0.0, 1.0);
        let start = (fraction * bar.maximum as f32).round() as usize;
        if self
            .lists
            .jump(&self.document.nodes[self.index.ids[&id]], start)
        {
            self.invalidate_paint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Direction, Document, Layer};
    use zeph_gameplay::{GameplayItem, GameplayItems};

    #[test]
    fn item_scrollbar_jumps_and_drags_without_selecting_a_row() -> anyhow::Result<()> {
        let document = Document::from_json(
            br#"{
            "schema_version":3,"startup_layer":"inventory",
            "layers":[{"layer":"inventory","focus":1}],"nodes":[
                {"id":1,"layer":"inventory","kind":{"type":"item_list","rows":4,
                    "variable":"inventory","selection":"selected"},
                    "layout":{"size":[240,160],"offset":[40,60]}},
                {"id":2,"layer":"inventory","kind":{"type":"button","intent":"resume"},
                    "layout":{"size":[100,32],"offset":[330,60]}}
            ]}"#,
        )?;
        let mut ui = Ui::new(document)?;
        ui.set_layer(Layer::named("inventory")?);
        ui.layout([640.0, 480.0], 1.0, [0.0; 4])?;
        let entries: Vec<_> = (0..4096)
            .map(|i| GameplayItem {
                id: format!("item-{i}"),
                label: format!("Item {i}"),
                icon: None,
            })
            .collect();
        let items = GameplayItems::try_from(entries.clone()).map_err(anyhow::Error::msg)?;
        ui.set_gameplay_items(1, &items, Some(""));

        let bar = ui.item_rows(1).unwrap().scrollbar(ui.scale()).unwrap();
        assert!(bar.thumb.size()[1] >= 8.0);
        let middle = bar.track.center();
        let bottom = [middle[0], bar.track.max[1] + 20.0];
        ui.pointer_down(8, middle);
        assert!(ui.captures(8));
        assert_eq!(ui.item_rows(1).unwrap().first, 2046);
        ui.pointer_up(8, middle);
        let thumb = ui
            .item_rows(1)
            .unwrap()
            .scrollbar(ui.scale())
            .unwrap()
            .thumb;
        ui.pointer_down(8, thumb.center());
        let button = ui.item(2).unwrap().rect.center();
        ui.pointer_down(9, button);
        assert!(ui.captures(8) && ui.captures(9));
        ui.pointer_move(8, bottom);
        ui.pointer_up(8, bottom);
        assert_eq!(ui.item_rows(1).unwrap().first, 4092);
        assert!(ui.item_selections.is_empty());
        ui.pointer_cancel(9);

        ui.navigate(Direction::Left);
        ui.navigate(Direction::Down);
        ui.pointer_down(9, button);
        ui.pointer_cancel(9);
        let mut relocated = entries;
        let active = relocated.remove(4093);
        relocated.insert(0, active);
        let items = GameplayItems::try_from(relocated).map_err(anyhow::Error::msg)?;
        ui.set_gameplay_items(1, &items, Some(""));
        assert_eq!(ui.focus(), Some(2));
        assert!(ui.item_rows(1).unwrap().first > 0);
        ui.navigate(Direction::Left);
        assert_eq!(ui.focus(), Some(1));
        assert_eq!(ui.item_rows(1).unwrap().first, 0);
        ui.activate();
        assert_eq!(ui.item_selections.pop(), Some((1, "item-4093".into())));

        let bar = ui.item_rows(1).unwrap().scrollbar(ui.scale()).unwrap();
        ui.pointer_down(8, bar.thumb.center());
        let short =
            GameplayItems::try_from(items.as_slice()[..4].to_vec()).map_err(anyhow::Error::msg)?;
        ui.set_gameplay_items(1, &short, Some(""));
        assert!(!ui.captures(8));
        ui.set_gameplay_items(1, &items, Some(""));
        ui.pointer_up(8, bottom);
        assert_eq!(ui.item_rows(1).unwrap().first, 0);
        assert!(ui.item_selections.is_empty());
        Ok(())
    }

    #[test]
    fn item_scroll_reveals_only_the_keyboard_row_in_the_parent_viewport() -> anyhow::Result<()> {
        let document = Document::from_json(
            br#"{
            "schema_version":3,"startup_layer":"inventory",
            "layers":[{"layer":"inventory","focus":1}],"nodes":[
                {"id":2,"layer":"inventory","layout":{"flow":"column","scroll_y":true,
                    "size":[240,60]}},
                {"id":1,"layer":"inventory","parent":2,"kind":{"type":"item_list","rows":4,
                    "variable":"inventory","selection":"selected"},"layout":{"size":[240,160]}}
            ]}"#,
        )?;
        let mut ui = Ui::new(document)?;
        ui.set_layer(Layer::named("inventory")?);
        ui.layout([640.0, 480.0], 1.0, [0.0; 4])?;
        let entries = (0..12)
            .map(|i| GameplayItem {
                id: format!("item-{i}"),
                label: format!("Item {i}"),
                icon: None,
            })
            .collect::<Vec<_>>();
        let items = GameplayItems::try_from(entries).map_err(anyhow::Error::msg)?;
        ui.set_gameplay_items(1, &items, Some(""));
        let bar = ui.item_rows(1).unwrap().scrollbar(ui.scale()).unwrap();
        ui.pointer_down(8, bar.track.center());
        assert!(!ui.captures(8));
        for _ in 0..3 {
            ui.navigate(Direction::Down);
            let rows = ui.item_rows(1).unwrap();
            let row = rows.row_bounds(rows.active - rows.first);
            assert_eq!(row.intersect(rows.bounds), row);
        }
        ui.activate();
        assert_eq!(ui.item_selections.pop(), Some((1, "item-3".into())));
        Ok(())
    }
}
