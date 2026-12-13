use eframe::egui;

use super::hierarchy_row_height;

#[derive(Clone, Copy)]
struct Selection {
    id: egui::Id,
    top: f32,
    row_height: f32,
    view_height: f32,
}

impl Selection {
    fn was_visible(self, offset: f32) -> bool {
        let center = self.top + self.row_height * 0.5;
        (offset..=offset + self.view_height).contains(&center)
    }
}

pub(in crate::editor) fn hierarchy_scroll(
    ui: &egui::Ui,
    salt: egui::IdSalt,
    rows: usize,
    selected: Option<(egui::Id, usize)>,
    reveal: Option<usize>,
    filter_changed: bool,
) -> egui::ScrollArea {
    let view_height = ui
        .available_rect_before_wrap()
        .intersect(ui.clip_rect())
        .height()
        .max(0.0);
    let row_height = hierarchy_row_height(ui);
    let gap = ui.spacing().item_spacing.y;
    let pitch = row_height + gap;
    // ScrollArea hashes the argument to id_salt before calling make_persistent_id.
    let id = ui.make_persistent_id(egui::IdSalt::new(salt));
    let current = selected.map(|(key, index)| Selection {
        id: key,
        top: index as f32 * pitch,
        row_height,
        view_height,
    });
    let previous = ui.data_mut(|data| {
        let last = data.get_temp::<Selection>(id);
        if let Some(row) = current {
            data.insert_temp(id, row);
        } else if last.is_some() {
            data.remove::<Selection>(id);
        }
        last
    });

    // A two-line wheel step should not skip rows when only one fits.
    let line = ui
        .ctx()
        .options(|options| options.input_options.line_scroll_speed);
    let step = (view_height - row_height).max(pitch);
    let scroll = egui::ScrollArea::vertical()
        .id_salt(salt)
        .min_scrolled_height(0.0)
        .max_height(view_height)
        .wheel_scroll_multiplier(egui::vec2(1.0, (step / (2.0 * line).max(1.0)).min(1.0)))
        .animated(false);

    let resized = previous.zip(current).filter(|(old, new)| {
        old.id == new.id && (old.view_height != new.view_height || old.row_height != new.row_height)
    });
    if reveal.is_none() {
        if filter_changed {
            return scroll.vertical_scroll_offset(0.0);
        }
        if resized.is_none() {
            return scroll;
        }
    }
    let offset = if filter_changed {
        0.0
    } else {
        egui::scroll_area::State::load(ui.ctx(), id).map_or(0.0, |state| state.offset.y)
    };
    let top = if let Some(index) = reveal {
        index as f32 * pitch
    } else if let Some((old, new)) = resized
        && old.was_visible(offset)
    {
        new.top
    } else {
        return scroll;
    };
    let free_height = (view_height - row_height).max(0.0);
    let limit = (rows as f32 * pitch - gap - view_height).max(0.0);
    scroll.vertical_scroll_offset(offset.clamp(top - free_height, top).clamp(0.0, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hierarchy_reveal_respects_scroll_position_and_filter_reset() {
        let context = egui::Context::default();
        let draw = |height, selected: usize, reveal, filter_changed| {
            let mut offset = None;
            let _ = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(180.0, height),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let scroll = hierarchy_scroll(
                        ui,
                        egui::IdSalt::new("tree"),
                        40,
                        Some((egui::Id::new(selected), selected)),
                        reveal,
                        filter_changed,
                    );
                    let output = scroll.show_rows(ui, hierarchy_row_height(ui), 40, |_, _| {});
                    offset = Some(output.state.offset.y);
                },
            );
            offset.unwrap()
        };
        let first = draw(100.0, 12, Some(12), false);
        assert!(first > 0.0);
        assert_eq!(draw(100.0, 10, Some(10), false), first);
        assert_eq!(draw(35.0, 10, None, true), 0.0);
        assert_eq!(draw(24.0, 10, None, false), 0.0);
        assert!(draw(24.0, 10, Some(10), true) > first);
    }

    #[test]
    fn one_row_hierarchy_wheel_reaches_the_adjacent_row() {
        let context = egui::Context::default();
        let draw = |events, reveal| {
            let mut offset = None;
            let _ = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(160.0, 22.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let scroll =
                        hierarchy_scroll(ui, egui::IdSalt::new("tree"), 40, None, reveal, false);
                    let height = hierarchy_row_height(ui);
                    let output = scroll.show_rows(ui, height, 40, |ui, rows| {
                        for _ in rows {
                            ui.allocate_space(egui::vec2(ui.available_width(), height));
                        }
                    });
                    assert!(output.inner_rect.contains(egui::pos2(40.0, 12.0)));
                    offset = Some(output.state.offset.y);
                },
            );
            offset.unwrap()
        };
        let first = draw(
            vec![egui::Event::PointerMoved(egui::pos2(40.0, 12.0))],
            Some(8),
        );
        draw(
            vec![
                egui::Event::PointerMoved(egui::pos2(40.0, 12.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, 2.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                },
            ],
            None,
        );
        for _ in 0..30 {
            if !context.input(|i| i.is_scrolling()) {
                break;
            }
            draw(vec![], None);
        }
        let last = draw(vec![], None);
        let adjacent = draw(vec![], Some(7));
        assert!(
            last < first && (last - adjacent).abs() < 0.01,
            "{first} -> {last}, expected {adjacent}"
        );
    }
}
