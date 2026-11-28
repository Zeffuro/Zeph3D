use eframe::egui::{
    self, Color32, CursorIcon, Id, PointerButton, Rect, Sense, Stroke, StrokeKind,
    scroll_area::ScrollAreaOutput, text_edit::TextEditOutput,
};

pub(super) fn panel_rect(pane: Rect) -> Option<Rect> {
    if pane.width() < 360.0 || pane.height() < 48.0 {
        return None;
    }
    let width = (pane.width() * 0.15).clamp(70.0, 110.0);
    Some(Rect::from_min_max(
        egui::pos2(pane.right() - width, pane.top()),
        pane.max,
    ))
}

pub(super) fn show(
    ui: &mut egui::Ui,
    source_id: Id,
    rect: Rect,
    area: &ScrollAreaOutput<TextEditOutput>,
) {
    let viewport_height = area.inner_rect.height();
    let content_height = area.content_size.y.max(viewport_height).max(1.0);
    let max_offset = content_height - viewport_height;
    let mut track = rect.shrink2(egui::vec2(6.0, 5.0));
    track.max.y = track.top() + track.height().min(content_height * 0.22).max(10.0);
    let thumb_height =
        (track.height() * viewport_height / content_height).clamp(8.0, track.height());
    let travel = track.height() - thumb_height;

    let thumb_at = |offset: f32| {
        let fraction = if max_offset > 0.0 {
            offset / max_offset
        } else {
            0.0
        };
        Rect::from_min_size(
            egui::pos2(
                track.left(),
                track.top() + travel * fraction.clamp(0.0, 1.0),
            ),
            egui::vec2(track.width(), thumb_height),
        )
    };

    let id = source_id.with("minimap");
    let mut state = area.state;
    let thumb = thumb_at(state.offset.y);
    let response = ui
        .interact(
            rect,
            id,
            if travel > 0.0 {
                Sense::click_and_drag() - Sense::FOCUSABLE
            } else {
                Sense::hover()
            },
        )
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("Click or drag to scroll through the script");
    let clicked = response.clicked_by(PointerButton::Primary);
    let dragged = response.dragged_by(PointerButton::Primary);
    let released = response.drag_stopped_by(PointerButton::Primary);
    let interacted = clicked || dragged || released;
    if travel > 0.0
        && interacted
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let started = response.drag_started_by(PointerButton::Primary);
        let start = ui
            .input(|input| input.pointer.press_origin())
            .unwrap_or(pointer);
        let grab = ui.ctx().data_mut(|data| {
            if clicked || started {
                let offset = if thumb.contains(start) {
                    start.y - thumb.top()
                } else {
                    thumb_height / 2.0
                };
                if started {
                    data.insert_temp(id, offset);
                }
                offset
            } else {
                data.get_temp(id).unwrap_or(thumb_height / 2.0)
            }
        });
        let fraction = ((pointer.y - track.top() - grab) / travel).clamp(0.0, 1.0);
        state.offset.y = max_offset * fraction;
        if state.offset.y != area.state.offset.y {
            state.store(ui.ctx(), area.id);
            ui.ctx().request_repaint();
        }
    }
    if interacted && ui.memory(|memory| memory.had_focus_last_frame(source_id)) {
        area.inner.response.request_focus();
    }

    let visuals = ui.visuals();
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, visuals.widgets.inactive.bg_fill);
    painter.vline(
        rect.left() + 0.5,
        rect.y_range(),
        visuals.widgets.inactive.bg_stroke,
    );
    let thumb = thumb_at(state.offset.y);
    painter.rect_filled(thumb, 2.0, visuals.selection.bg_fill.gamma_multiply(0.37));
    paint_code(
        &painter,
        track,
        content_height,
        &area.inner.galley,
        visuals.weak_text_color(),
    );
    let outline = if response.hovered() || response.dragged() {
        0.9
    } else {
        0.6
    };
    painter.rect_stroke(
        thumb,
        2.0,
        Stroke::new(1.0, visuals.selection.stroke.color.gamma_multiply(outline)),
        StrokeKind::Inside,
    );
}

fn paint_code(
    painter: &egui::Painter,
    track: Rect,
    content_height: f32,
    galley: &egui::text::Galley,
    fallback: Color32,
) {
    const GLYPH_SCALE: f32 = 0.16;
    const MIN_ROW_PITCH: f32 = 1.5;

    let rows = &galley.rows;
    let budget = (track.height() / MIN_ROW_PITCH).max(1.0) as usize;
    let stride = rows.len().div_ceil(budget).max(1);
    let scale = track.height() / content_height;
    let mut mesh = egui::Mesh::default();
    for row in rows.iter().step_by(stride) {
        let y = track.top() + (row.rect().center().y + 4.0) * scale;
        let mut append = |start, end, color: Color32| {
            mesh.add_colored_rect(
                Rect::from_min_max(egui::pos2(start, y - 0.55), egui::pos2(end, y + 0.55)),
                color.gamma_multiply(0.68),
            );
        };
        let mut run: Option<(f32, f32, Color32)> = None;
        let mut remaining = 12;
        for glyph in row.glyphs.iter().take(100) {
            let x = track.left() + 3.0 + glyph.pos.x * GLYPH_SCALE;
            if x >= track.right() - 3.0 {
                break;
            }
            if glyph.chr.is_whitespace() {
                continue;
            }
            let width = (glyph.advance_width * GLYPH_SCALE * 0.92).max(0.5);
            let right = (x + width).min(track.right() - 2.0);
            let color = row
                .visuals
                .mesh
                .vertices
                .get(glyph.first_vertex as usize)
                .map_or(fallback, |vertex| vertex.color);
            if let Some((start, end, previous_color)) = run.take() {
                if previous_color == color && x <= end + 0.35 {
                    run = Some((start, right.max(end), color));
                    continue;
                }
                append(start, end, previous_color);
                remaining -= 1;
                if remaining == 0 {
                    break;
                }
            }
            run = Some((x, right, color));
        }
        if let Some((start, end, color)) = run {
            append(start, end, color);
        }
    }
    painter.add(egui::Shape::Mesh(mesh.into()));
}
