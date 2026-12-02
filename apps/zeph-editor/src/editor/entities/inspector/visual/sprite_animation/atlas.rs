use eframe::egui::{self, Color32, Pos2, Rect, Stroke, StrokeKind, Vec2, pos2, vec2};

use super::property_row;

const MAX_GRID_LINES_PER_AXIS: u32 = 128;

pub(super) struct Grid {
    cell: [u32; 2],
    spacing: [u32; 2],
    margin: [u32; 2],
}

impl Grid {
    pub(super) fn new(size: [u32; 2]) -> Self {
        Self {
            cell: size.map(|axis| axis.min(128)),
            spacing: [0; 2],
            margin: [0; 2],
        }
    }

    pub(super) fn fields(&mut self, ui: &mut egui::Ui, size: [u32; 2]) {
        pair(ui, "Cell size", ["W ", "H "], &mut self.cell, 1, size);
        pair(ui, "Spacing", ["X ", "Y "], &mut self.spacing, 0, size);
        pair(ui, "Margin", ["X ", "Y "], &mut self.margin, 0, size);
    }

    fn stride(&self, axis: usize) -> u32 {
        self.cell[axis] + self.spacing[axis]
    }

    fn count(&self, axis: usize, size: u32) -> u32 {
        size.saturating_sub(self.margin[axis])
            .checked_sub(self.cell[axis])
            .map_or(0, |available| available / self.stride(axis) + 1)
    }

    pub(super) fn frame_at(&self, size: [u32; 2], point: [u32; 2]) -> Option<[u32; 4]> {
        let origin = |axis: usize| {
            let offset = point[axis].checked_sub(self.margin[axis])?;
            let stride = self.stride(axis);
            let index = offset / stride;
            (index < self.count(axis, size[axis]) && offset % stride < self.cell[axis])
                .then_some(self.margin[axis] + index * stride)
        };
        Some([origin(0)?, origin(1)?, self.cell[0], self.cell[1]])
    }

    pub(super) fn first_frame(&self, size: [u32; 2]) -> [u32; 4] {
        self.frame_at(size, self.margin).unwrap_or([0, 0, 1, 1])
    }
}

fn pair(
    ui: &mut egui::Ui,
    title: &str,
    prefixes: [&str; 2],
    values: &mut [u32; 2],
    min: u32,
    limits: [u32; 2],
) {
    property_row(ui, title, |ui, label| {
        ui.horizontal_wrapped(|ui| {
            for ((value, prefix), limit) in values.iter_mut().zip(prefixes).zip(limits) {
                ui.add(
                    egui::DragValue::new(value)
                        .prefix(prefix)
                        .suffix(" px")
                        .range(min..=limit),
                )
                .labelled_by(label);
            }
        });
    });
}

const FULL_UV: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));

pub(super) fn pick_frame(
    ui: &mut egui::Ui,
    texture: egui::TextureId,
    size: [u32; 2],
    grid: &Grid,
    selected: Option<[u32; 4]>,
) -> Option<[u32; 4]> {
    let pixels = vec2(size[0] as f32, size[1] as f32);
    let scale = (ui.available_width() / pixels.x).min(260.0 / pixels.y);
    let (rect, response) = ui.allocate_exact_size(pixels * scale, egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0, ui.visuals().faint_bg_color);
    painter.image(texture, rect, FULL_UV, Color32::WHITE);
    let color = ui.visuals().text_color().gamma_multiply(0.35);
    let project = |uv: Pos2| rect.min + uv.to_vec2() * rect.size();
    for (axis, span) in size.into_iter().enumerate() {
        let count = grid.count(axis, span);
        if count > MAX_GRID_LINES_PER_AXIS {
            continue;
        }
        for index in 0..count {
            let start = grid.margin[axis] + index * grid.stride(axis);
            let end = start + grid.cell[axis];
            for pixel in [start, end] {
                let t = pixel as f32 / span as f32;
                let (from, to) = if axis == 0 {
                    (pos2(t, 0.0), pos2(t, 1.0))
                } else {
                    (pos2(0.0, t), pos2(1.0, t))
                };
                painter.line_segment([project(from), project(to)], Stroke::new(0.75, color));
            }
        }
    }
    let hover = response.hover_pos().and_then(|point| {
        let offset = ((point - rect.min) / rect.size()) * pixels;
        grid.frame_at(size, [offset.x as u32, offset.y as u32])
    });
    for (frame, color) in [
        (selected, ui.visuals().selection.stroke.color),
        (hover, ui.visuals().text_color()),
    ] {
        if let Some(frame) = frame.filter(|&frame| frame_fits(frame, size)) {
            let uv = frame_uv(frame, size);
            painter.rect_stroke(
                Rect::from_min_max(project(uv.min), project(uv.max)),
                0,
                Stroke::new(1.5, color),
                StrokeKind::Inside,
            );
        }
    }
    response.clicked().then_some(hover).flatten()
}

pub(super) fn preview(
    ui: &mut egui::Ui,
    texture: egui::TextureId,
    size: [u32; 2],
    frame: [u32; 4],
) {
    let pixels = vec2(frame[2] as f32, frame[3] as f32);
    let available = vec2(ui.available_width(), 144.0);
    let fit = |pixels: Vec2| (available.x / pixels.x).min(available.y / pixels.y);
    let (rect, _) = ui.allocate_exact_size(pixels * fit(pixels), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0, ui.visuals().faint_bg_color);
        painter.image(texture, rect, frame_uv(frame, size), Color32::WHITE);
    }
}

fn frame_uv([x, y, width, height]: [u32; 4], [atlas_w, atlas_h]: [u32; 2]) -> Rect {
    let x_norm = |value| value as f32 / atlas_w as f32;
    let y_norm = |value| value as f32 / atlas_h as f32;
    Rect::from_min_max(
        pos2(x_norm(x), y_norm(y)),
        pos2(x_norm(x + width), y_norm(y + height)),
    )
}

pub(super) fn frame_fits([x, y, w, h]: [u32; 4], [width, height]: [u32; 2]) -> bool {
    w > 0 && h > 0 && w <= width.saturating_sub(x) && h <= height.saturating_sub(y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprite_atlas_grid_rejects_padding_and_partial_cells() {
        let size = [902, 902];
        let grid = Grid {
            cell: [128; 2],
            spacing: [1; 2],
            margin: [0; 2],
        };
        assert_eq!(grid.frame_at(size, [650, 30]), Some([645, 0, 128, 128]));
        assert_eq!(grid.frame_at(size, [10, 130]), Some([0, 129, 128, 128]));
        assert_eq!(grid.frame_at(size, [150, 140]), Some([129, 129, 128, 128]));
        assert_eq!(grid.frame_at(size, [128, 130]), None);
        assert_eq!(grid.frame_at(size, [150, 128]), None);
        assert_eq!(grid.frame_at(size, [901, 901]), Some([774, 774, 128, 128]));
        assert_eq!(grid.frame_at([901, 902], [900, 901]), None);
        assert_eq!(grid.frame_at(size, [902, 901]), None);

        let grid = Grid {
            margin: [4, 2],
            ..grid
        };
        assert_eq!(grid.frame_at(size, [3, 20]), None);
        assert_eq!(grid.frame_at(size, [5, 1]), None);
        assert_eq!(grid.frame_at(size, [4, 2]), Some([4, 2, 128, 128]));
        assert_eq!(grid.frame_at(size, [779, 12]), None);
        let uv = frame_uv([129, 129, 128, 128], size);
        assert_eq!(uv.min, pos2(129.0 / 902.0, 129.0 / 902.0));
        assert_eq!(uv.max, pos2(257.0 / 902.0, 257.0 / 902.0));
    }
}
