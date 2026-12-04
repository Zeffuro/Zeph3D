use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use zeph_rhi::{MAX_UI_VERTICES, Vertex};
use zeph_ui::{
    ChoiceRows, Document, ImageFit, Layer, MAX_ENTRY_BYTES, Node, Rect, ScrollPanel, TextView, Ui,
    Widget, WidgetId,
};

use super::{FONT_CELL, FONT_GRID, images, labels::Labels, text_effects};
use crate::geometry::QUAD_VERTICES;

mod buttons;
mod captions;

use captions::Caption;

const PANEL: [f32; 4] = [0.026, 0.045, 0.072, 1.0];
const CONTROL: [f32; 4] = [0.055, 0.105, 0.145, 1.0];
const FOCUS: [f32; 4] = [0.055, 0.29, 0.34, 1.0];
const HOVER: [f32; 4] = [0.073, 0.19, 0.24, 1.0];
const TRACK: [f32; 4] = [0.145, 0.255, 0.32, 1.0];
const ACCENT: [f32; 4] = [0.15, 0.79, 0.84, 1.0];
const TEXT: [f32; 4] = [0.84, 0.93, 0.98, 1.0];
const MUTED: [f32; 4] = [0.49, 0.64, 0.74, 1.0];

pub(super) fn validate_budget(
    document: &Document,
    glyph_reserve: impl Fn(WidgetId) -> usize,
) -> Result<()> {
    ensure!(
        required_vertices(document, glyph_reserve)? <= MAX_UI_VERTICES,
        "runtime UI exceeds the vertex submission limit of {MAX_UI_VERTICES}"
    );
    Ok(())
}

pub(super) fn required_vertices(
    document: &Document,
    glyph_reserve: impl Fn(WidgetId) -> usize,
) -> Result<usize> {
    let mut legacy_quads = 0;
    let mut page_quads = BTreeMap::<Layer, usize>::new();
    document.visit_widgets(|node, layer| {
        let frame = document
            .button_fills(node)
            .is_some_and(|fills| fills.frame.width > 0.0);
        let quads = widget_quads(&document.styled_node(node), &glyph_reserve) + usize::from(frame);
        if matches!(layer, Layer::Named(_)) {
            *page_quads.entry(layer).or_default() += quads;
        } else {
            legacy_quads += quads;
        }
    })?;
    Ok(page_quads.into_values().fold(legacy_quads, usize::max) * QUAD_VERTICES)
}

fn widget_quads(node: &Node, glyph_reserve: &impl Fn(WidgetId) -> usize) -> usize {
    let image_quads = node.image.as_ref().map_or(0, |image| match image.fit {
        ImageFit::NineSlice(slice) => 8 + usize::from(slice.draw_center),
        _ => 1,
    });
    let fills = match node.kind {
        Widget::Panel => {
            image_quads + usize::from(draws_panel(node)) + 2 * usize::from(node.layout.scroll_y)
        }
        Widget::Button { .. } => 1,
        Widget::Section { .. } => 2,
        Widget::Image => return image_quads,
        Widget::ProgressBar { .. } => return 2,
        Widget::TextEntry => {
            let hint = if node.typeface.is_some() {
                2 * node.text.len()
            } else {
                glyph_count(&node.text)
            };
            return 4 + (2 * MAX_ENTRY_BYTES).max(hint);
        }
        Widget::Slider { .. } | Widget::Toggle { .. } => 3,
        Widget::ChoiceList { rows, .. } => {
            let visible = usize::from(rows).min(node.choices.len());
            let longest = node
                .choices
                .iter()
                .map(|choice| glyph_count(&choice.label))
                .max()
                .unwrap_or(0);
            return 3 + visible * (1 + longest);
        }
        Widget::ItemList {
            rows, show_icons, ..
        } => {
            return 3 + usize::from(rows)
                * (1 + usize::from(show_icons)
                    + crate::MAX_GAMEPLAY_TEXT_BYTES * node.text_effects.draw_layers());
        }
        Widget::Label => 0,
        Widget::ShapedLabel { .. } => return 2 * node.text.len() * node.text_effects.draw_layers(),
    };
    let authored_glyphs = glyph_count(&node.text);
    let authored_glyphs = if node.typeface.is_some() {
        authored_glyphs.max(2 * node.text.len())
    } else if node.uses_proportional_text() {
        authored_glyphs.max(zeph_text::layout(&node.text, f32::MAX, f32::MAX, false).len())
    } else {
        authored_glyphs
    };
    fills + authored_glyphs.max(glyph_reserve(node.id)) * node.text_effects.draw_layers()
}

fn glyph_count(text: &str) -> usize {
    text.bytes().filter(u8::is_ascii_graphic).count()
}

fn draws_panel(node: &Node) -> bool {
    node.image.is_none() && node.style != "container"
}

pub(super) struct Overrides<'a> {
    pub text: Option<(WidgetId, &'a str)>,
    pub progress: &'a super::progress::Values,
}

pub(super) fn append(
    ui: &Ui,
    size: [f32; 2],
    opaque: &mut Vec<Vertex>,
    glyphs: &mut Vec<Vertex>,
    images: &mut images::Paint,
    labels: &mut Labels,
    overrides: Overrides<'_>,
) -> Result<()> {
    let mut batch = Batch {
        size,
        opaque,
        glyphs,
        atlas_size: labels.atlas_size(),
    };
    let scale = ui.scale();
    let depth_step = 0.01 / (ui.items().len() + 1) as f32;
    for (index, item) in ui.items().iter().enumerate() {
        let clip = item.rect.intersect(item.clip);
        if clip.is_empty() {
            continue;
        }
        let node = &ui.document().nodes[item.node_index];
        let text = overrides
            .text
            .filter(|(id, _)| *id == item.id)
            .map_or(node.text.as_str(), |(_, text)| text);
        let depth = 0.99 + index as f32 * depth_step;
        if let Some(image) = node.image.as_deref() {
            images.push(item, image, depth, size, scale);
        }
        let control = match (item.enabled, ui.focus(), ui.hover()) {
            (true, Some(id), _) if id == item.id => FOCUS,
            (true, _, Some(id)) if id == item.id => HOVER,
            (true, _, _) => CONTROL,
            (false, _, _) => PANEL,
        };
        let mut label_clip = clip;
        match node.kind {
            Widget::Panel => {
                if draws_panel(node) {
                    batch.quad(item.rect, clip, depth, PANEL, None)?;
                }
                if node.layout.scroll_y
                    && let Some(panel) = ui.scroll_panel(item.id)
                {
                    batch.scrollbar(panel, clip, scale, depth, depth_step)?;
                }
            }
            Widget::Button { .. } => {
                if let Some(fills) = ui.document().button_fills(node) {
                    buttons::paint(&mut batch, ui, item, fills, (depth, depth_step))?;
                } else {
                    batch.quad(item.rect, clip, depth, control, None)?;
                }
            }
            Widget::Section { .. } => {
                batch.quad(item.rect, clip, depth, control, None)?;
                let center = f32::midpoint(item.rect.min[1], item.rect.max[1]);
                let [left, right] = [item.rect.min[0], item.rect.max[0]];
                let size = 10.0 * scale;
                let symbol = if ui.section_open(item.id) == Some(true) {
                    "-"
                } else {
                    "+"
                };
                if right - left >= 24.0 * scale {
                    batch.bitmap_text(
                        symbol,
                        [right - 18.0 * scale, center - size * 0.5],
                        (size, size),
                        clip,
                        text_effects::Layer::foreground(
                            depth + depth_step * 0.75,
                            if item.enabled { TEXT } else { MUTED },
                        ),
                    )?;
                }
                label_clip.max[0] = label_clip.max[0].min(right - 24.0 * scale);
            }
            Widget::ProgressBar { ref bar } => {
                let bar = overrides.progress.bar(item.id, bar);
                let rgba = |[r, g, b]: [f32; 3]| [r, g, b, 1.0];
                batch.quad(item.rect, clip, depth, rgba(bar.track), None)?;
                let filled = overrides.progress.filled(item.id, bar, item.rect);
                batch.quad(filled, clip, depth + depth_step * 0.5, rgba(bar.fill), None)?;
                continue;
            }
            Widget::Image => continue,
            Widget::TextEntry => {
                batch.quad(item.rect, clip, depth, control, None)?;
                if let Some(view) = ui.text_view(item.id) {
                    if node.typeface.is_some() && view.text.is_empty() && view.caret.is_none() {
                        let mut rect = view.bounds;
                        rect.min[1] = view.text_top;
                        batch.shaped_caption(
                            item,
                            node,
                            text,
                            Caption {
                                rect,
                                clip: clip.intersect(view.bounds),
                                font_size: view.glyph_size / scale,
                                glyph_size: view.glyph_size,
                                wrap: false,
                            },
                            None,
                            labels,
                            images,
                            std::iter::once(text_effects::Layer::foreground(
                                depth + depth_step * 0.75,
                                MUTED,
                            )),
                        )?;
                    } else {
                        let atlas = node.typeface.as_ref().map(|id| (item, id, &mut *images));
                        batch.entry(view, text, clip, depth, depth_step, atlas)?;
                    }
                }
                continue;
            }
            Widget::Slider {
                min, max, value, ..
            } => {
                batch.quad(item.rect, clip, depth, control, None)?;
                let [left, _] = item.rect.min;
                let [right, bottom] = item.rect.max;
                let track = Rect {
                    min: [left, bottom - 6.0 * scale],
                    max: [right, bottom - 3.0 * scale],
                };
                batch.quad(track, clip, depth + depth_step * 0.25, TRACK, None)?;
                let progress = Rect {
                    max: [
                        left + (right - left) * ((value - min) / (max - min)),
                        track.max[1],
                    ],
                    ..track
                };
                batch.quad(progress, clip, depth + depth_step * 0.5, ACCENT, None)?;
            }
            Widget::Toggle { setting } => {
                batch.quad(item.rect, clip, depth, control, None)?;
                let center = f32::midpoint(item.rect.min[1], item.rect.max[1]);
                let right = item.rect.max[0] - 10.0 * scale;
                let left = right - 34.0 * scale;
                let checked = ui.toggle_value(setting);
                let track = Rect {
                    min: [left, center - 9.0 * scale],
                    max: [right, center + 9.0 * scale],
                };
                let track_color = if checked && item.enabled {
                    FOCUS
                } else {
                    TRACK
                };
                batch.quad(track, clip, depth + depth_step * 0.25, track_color, None)?;
                let thumb_x = if checked {
                    right - 15.0 * scale
                } else {
                    left + 3.0 * scale
                };
                let thumb = Rect {
                    min: [thumb_x, center - 6.0 * scale],
                    max: [thumb_x + 12.0 * scale, center + 6.0 * scale],
                };
                let thumb_color = if checked && item.enabled {
                    ACCENT
                } else {
                    MUTED
                };
                batch.quad(thumb, clip, depth + depth_step * 0.5, thumb_color, None)?;
                label_clip.max[0] = label_clip.max[0].min(left - 8.0 * scale);
            }
            Widget::ChoiceList { .. } => {
                if let Some(rows) = ui.choice_rows(item.id) {
                    batch.choices(
                        rows,
                        scale,
                        depth,
                        depth_step,
                        item.enabled,
                        ui.focus() == Some(item.id),
                    )?;
                }
                continue;
            }
            Widget::ItemList { .. } => {
                if let Some(rows) = ui.item_rows(item.id) {
                    batch.item_list(ui, item, node, rows, images, labels, depth, depth_step)?;
                }
                continue;
            }
            Widget::Label | Widget::ShapedLabel { .. } => {}
        }
        let proportional = node.uses_proportional_text() && labels.is_shaped();
        let label_color = if proportional
            && matches!(node.style.as_str(), "" | "shaped")
            && !matches!(node.kind, Widget::ShapedLabel { .. })
        {
            if item.enabled { TEXT } else { MUTED }
        } else {
            label_color(node, item.enabled)
        };
        let font_size = node.resolved_font_size(labels.is_shaped());
        let glyph_size = font_size * scale;
        let layers = text_effects::layers(node.text_effects, depth, depth_step, label_color, scale);
        let is_section = matches!(node.kind, Widget::Section { .. });
        let label_right = if is_section {
            item.rect.max[0] - 24.0 * scale
        } else {
            item.rect.max[0]
        };
        let shaped = match node.kind {
            Widget::ShapedLabel { wrap } => Some((item.rect, wrap)),
            Widget::Button { .. } | Widget::Section { .. } | Widget::Label if proportional => {
                let [width, height] = item.rect.size();
                let pad = if matches!(node.kind, Widget::Button { .. } | Widget::Section { .. }) {
                    (10.0 * scale).min(width * 0.5)
                } else {
                    0.0
                };
                let top = ((height - glyph_size) * 0.5).max(0.0);
                Some((
                    Rect {
                        min: [item.rect.min[0] + pad, item.rect.min[1] + top],
                        max: [(item.rect.max[0] - pad).min(label_right), item.rect.max[1]],
                    },
                    false,
                ))
            }
            _ => None,
        };
        if let Some((rect, wrap)) = shaped {
            if rect.is_empty() {
                continue;
            }
            batch.shaped_caption(
                item,
                node,
                text,
                Caption {
                    rect,
                    clip: label_clip,
                    font_size,
                    glyph_size,
                    wrap,
                },
                None,
                labels,
                images,
                layers,
            )?;
            continue;
        }
        let mut origin = item.rect.min;
        let height = item.rect.max[1] - origin[1];
        let pad = match node.kind {
            Widget::Button { .. }
            | Widget::Section { .. }
            | Widget::Slider { .. }
            | Widget::Toggle { .. } => 10.0 * scale,
            _ => 0.0,
        };
        origin[0] += pad;
        origin[1] += ((height - glyph_size) * 0.5).max(0.0);
        let advance = (glyph_size + node.text_format.letter_spacing * scale).max(0.0);
        let width = if text.is_empty() {
            0.0
        } else {
            (text.len() - 1) as f32 * advance + glyph_size
        };
        origin[0] += node.text_format.alignment.layout().offset(
            (item.rect.max[0] - pad).min(label_right) - origin[0] - width,
            false,
        );
        for layer in layers {
            batch.bitmap_text(text, origin, (glyph_size, advance), label_clip, layer)?;
        }
    }
    Ok(())
}

fn label_color(node: &Node, enabled: bool) -> [f32; 4] {
    match node.style.as_str() {
        "display" => TEXT,
        "title" => ACCENT,
        "hint" => MUTED,
        _ if !enabled => MUTED,
        _ => TEXT,
    }
}

struct Batch<'a> {
    size: [f32; 2],
    opaque: &'a mut Vec<Vertex>,
    glyphs: &'a mut Vec<Vertex>,
    atlas_size: [f32; 2],
}

impl Batch<'_> {
    fn entry(
        &mut self,
        view: TextView<'_>,
        hint: &str,
        clip: Rect,
        depth: f32,
        step: f32,
        mut atlas: Option<(&zeph_ui::Item, &zeph_asset::AssetId, &mut images::Paint)>,
    ) -> Result<()> {
        let clip = clip.intersect(view.bounds);
        let size = view.glyph_size;
        let origin = [view.bounds.min[0], view.text_top];
        let start = |x: f32| origin[0] + (x - view.scroll) * size;
        if !view.selection.is_empty() {
            let rect = Rect {
                min: [start(view.selection_x[0]), origin[1]],
                max: [start(view.selection_x[1]), origin[1] + size],
            };
            self.quad(rect, clip, depth + step * 0.5, HOVER, None)?;
        }
        if let Some([left, right]) = view.composition_x {
            let underline = Rect {
                min: [start(left), origin[1] + size - 1.0],
                max: [start(right), origin[1] + size + 1.0],
            };
            self.quad(underline, clip, depth + step * 0.875, ACCENT, None)?;
        }
        if let Some(caret) = view.caret_x {
            let x = start(caret);
            let rect = Rect {
                min: [x, origin[1]],
                max: [x + size * 0.12, origin[1] + size],
            };
            self.quad(rect, clip, depth + step * 0.875, ACCENT, None)?;
        }
        let depth = depth + step * 0.75;
        if view.text.is_empty() && view.caret.is_none() {
            return self.text(hint, origin, size, clip, depth, MUTED);
        }
        if let Some(glyphs) = view.glyphs {
            for glyph in glyphs {
                let rect = Rect {
                    min: [start(glyph.min[0]), origin[1] + glyph.min[1] * size],
                    max: [start(glyph.max[0]), origin[1] + glyph.max[1] * size],
                };
                if glyph.source == zeph_text::GlyphSource::Project {
                    let (item, id, images) =
                        atlas.as_mut().expect("project entry glyph has a typeface");
                    let layer = text_effects::Layer::foreground(depth, TEXT);
                    images.push_glyph(item, id, rect, clip, self.size, layer, glyph.texels)?;
                } else {
                    self.quad_with_texels(rect, clip, depth, TEXT, Some(glyph.texels))?;
                }
            }
            Ok(())
        } else {
            self.text(view.bitmap, origin, size, clip, depth, TEXT)
        }
    }

    fn scrollbar(
        &mut self,
        panel: ScrollPanel,
        clip: Rect,
        scale: f32,
        depth: f32,
        step: f32,
    ) -> Result<()> {
        let Some(handle) = panel.thumb(scale) else {
            return Ok(());
        };
        self.quad(panel.track, clip, depth + step * 0.25, TRACK, None)?;
        self.quad(handle, clip, depth + step * 0.5, MUTED, None)
    }

    fn choices(
        &mut self,
        rows: ChoiceRows<'_>,
        scale: f32,
        depth: f32,
        step: f32,
        enabled: bool,
        focused: bool,
    ) -> Result<()> {
        let viewport = rows.bounds;
        let scrolling = rows.visible.len() < rows.total;
        let bar_width = if scrolling { 8.0 * scale } else { 0.0 };
        let row_right = (viewport.max[0] - bar_width).max(viewport.min[0]);
        self.quad(viewport, viewport, depth, PANEL, None)?;
        for (slot, choice) in rows.visible.iter().enumerate() {
            let index = slot + rows.first;
            let rect = rows.row_bounds(slot);
            let fill = Rect {
                max: [row_right, (rect.max[1] - scale).max(rect.min[1])],
                ..rect
            };
            let selected = rows.selected == Some(index);
            let (background, foreground) =
                row_colors(enabled, focused && rows.active == index, selected);
            self.quad(fill, viewport, depth + step * 0.25, background, None)?;
            let size = (12.0 * scale).min(fill.size()[1]);
            let origin = [
                rect.min[0] + 8.0 * scale,
                rect.min[1] + (fill.size()[1] - size) * 0.5,
            ];
            self.text(
                &choice.label,
                origin,
                size,
                fill.intersect(viewport),
                depth + step * 0.75,
                foreground,
            )?;
        }
        if scrolling {
            let bar = Rect {
                min: [row_right, viewport.min[1]],
                ..viewport
            };
            self.quad(bar, viewport, depth + step * 0.25, TRACK, None)?;
            let row = bar.size()[1] / rows.total as f32;
            let thumb = Rect {
                min: [row_right, bar.min[1] + row * rows.first as f32],
                max: [
                    bar.max[0],
                    bar.min[1] + row * (rows.first + rows.visible.len()) as f32,
                ],
            };
            self.quad(thumb, viewport, depth + step * 0.5, MUTED, None)?;
        }
        Ok(())
    }

    fn text(
        &mut self,
        text: &str,
        origin: [f32; 2],
        size: f32,
        clip: Rect,
        depth: f32,
        color: [f32; 4],
    ) -> Result<()> {
        self.bitmap_text(
            text,
            origin,
            (size, size),
            clip,
            text_effects::Layer::foreground(depth, color),
        )
    }

    fn bitmap_text(
        &mut self,
        text: &str,
        origin: [f32; 2],
        (size, advance): (f32, f32),
        clip: Rect,
        layer: text_effects::Layer,
    ) -> Result<()> {
        if size <= 0.0 || clip.is_empty() {
            return Ok(());
        }
        for (index, character) in text.bytes().enumerate() {
            if !character.is_ascii_graphic() {
                continue;
            }
            let x = origin[0] + index as f32 * advance;
            if x + layer.offset[0] - layer.radius >= clip.max[0] {
                break;
            }
            let rect = Rect {
                min: [x, origin[1]],
                max: [x + size, origin[1] + size],
            };
            self.glyph(
                rect,
                clip,
                layer,
                bitmap_texels(u32::from(character - b'!')),
            )?;
        }
        Ok(())
    }
    fn glyph(
        &mut self,
        rect: Rect,
        clip: Rect,
        layer: text_effects::Layer,
        texels: [[f32; 2]; 2],
    ) -> Result<()> {
        let glyph = layer.paint(rect, texels, self.atlas_size);
        let start = self.glyphs.len();
        self.quad_with_texels(
            glyph.rect,
            clip,
            layer.depth,
            layer.color,
            Some(glyph.texels),
        )?;
        glyph.encode(&mut self.glyphs[start..]);
        Ok(())
    }

    fn quad(
        &mut self,
        rect: Rect,
        clip: Rect,
        depth: f32,
        color: [f32; 4],
        tile: Option<u32>,
    ) -> Result<()> {
        let texels = tile.map(bitmap_texels);
        self.quad_with_texels(rect, clip, depth, color, texels)
    }

    fn quad_with_texels(
        &mut self,
        rect: Rect,
        clip: Rect,
        depth: f32,
        color: [f32; 4],
        texels: Option<[[f32; 2]; 2]>,
    ) -> Result<()> {
        let clipped = rect.intersect(clip);
        if clipped.is_empty() {
            return Ok(());
        }
        ensure!(
            self.opaque.len() + self.glyphs.len() + QUAD_VERTICES <= MAX_UI_VERTICES,
            "runtime UI exceeds the vertex submission limit"
        );
        let [left, top] = clipped.min;
        let [right, bottom] = clipped.max;
        let corners = [[left, top], [left, bottom], [right, bottom], [right, top]];
        let batch = if texels.is_some() {
            &mut self.glyphs
        } else {
            &mut self.opaque
        };
        batch.extend([0, 1, 2, 0, 2, 3].map(|index| {
            let point = corners[index];
            let uv = texels.map_or([0.0; 2], |[min, max]| {
                std::array::from_fn(|axis| {
                    let fraction =
                        (point[axis] - rect.min[axis]) / (rect.max[axis] - rect.min[axis]);
                    (min[axis] + fraction * (max[axis] - min[axis])) / self.atlas_size[axis]
                })
            });
            Vertex {
                clip_position: [
                    2.0 * point[0] / self.size[0] - 1.0,
                    1.0 - 2.0 * point[1] / self.size[1],
                    depth,
                    1.0,
                ],
                uv,
                color,
                ..Vertex::default()
            }
        }));
        Ok(())
    }
}

fn row_colors(enabled: bool, active: bool, selected: bool) -> ([f32; 4], [f32; 4]) {
    match (enabled, active, selected) {
        (false, _, _) => (PANEL, MUTED),
        (true, true, true) => (FOCUS, ACCENT),
        (true, true, false) => (FOCUS, TEXT),
        (true, false, true) => (HOVER, ACCENT),
        (true, false, false) => (CONTROL, TEXT),
    }
}

fn bitmap_texels(tile: u32) -> [[f32; 2]; 2] {
    let min =
        [tile % FONT_GRID[0], tile / FONT_GRID[0]].map(|cell| (cell * FONT_CELL) as f32 + 0.5);
    [min, min.map(|pixel| pixel + (FONT_CELL - 1) as f32)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_pages_share_the_overlay_budget_one_page_at_a_time() -> Result<()> {
        let text = "X".repeat(220);
        let pages = serde_json::json!({
            "schema_version":3,"startup_layer":"inventory",
            "layers":[{"layer":"inventory"},{"layer":"map"}],
            "nodes":[
                {"id":1,"layer":"inventory","kind":{"type":"panel"}},
                {"id":2,"parent":1,"kind":{"type":"shaped_label"},"text":text},
                {"id":3,"layer":"map","kind":{"type":"panel"}},
                {"id":4,"parent":3,"kind":{"type":"shaped_label"},"text":text}
            ]
        });
        let mut document = Document::from_json(&serde_json::to_vec(&pages)?)?;
        validate_budget(&document, |_| 0)?;
        document.nodes[2].layer = Some(Layer::named("inventory")?);
        assert!(validate_budget(&document, |_| 0).is_err());
        Ok(())
    }

    #[test]
    fn clipped_glyph_uses_matching_subregion_of_its_atlas_cell() -> Result<()> {
        let mut opaque = Vec::new();
        let mut glyphs = Vec::new();
        let mut batch = Batch {
            size: [16.0, 16.0],
            opaque: &mut opaque,
            glyphs: &mut glyphs,
            atlas_size: [128.0, 64.0],
        };
        let rect = Rect {
            min: [0.0, 0.0],
            max: [8.0, 8.0],
        };
        let clip = Rect {
            min: [4.0, 2.0],
            max: [8.0, 8.0],
        };
        batch.quad(rect, clip, 0.99, TEXT, Some(17))?;
        assert!(opaque.is_empty());
        assert_eq!(glyphs.len(), QUAD_VERTICES);
        assert_eq!(glyphs[0].clip_position, [-0.5, 0.75, 0.99, 1.0]);
        assert_eq!(glyphs[0].uv, [12.0 / 128.0, 10.25 / 64.0]);
        assert_eq!(glyphs[2].uv, [15.5 / 128.0, 15.5 / 64.0]);
        Ok(())
    }
}
