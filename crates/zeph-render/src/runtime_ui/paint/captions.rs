use zeph_ui::{Item, ItemRows};

use super::*;

pub(super) struct Caption {
    pub rect: Rect,
    pub clip: Rect,
    pub font_size: f32,
    pub glyph_size: f32,
    pub wrap: bool,
}

impl Batch<'_> {
    #[expect(
        clippy::too_many_arguments,
        reason = "Captions share layout and atlas state across widgets and list rows"
    )]
    pub(super) fn shaped_caption(
        &mut self,
        item: &Item,
        node: &Node,
        text: &str,
        caption: Caption,
        row: Option<usize>,
        labels: &mut Labels,
        images: &mut images::Paint,
        layers: impl Iterator<Item = text_effects::Layer>,
    ) -> Result<()> {
        let Caption {
            rect,
            clip,
            font_size,
            glyph_size,
            wrap,
        } = caption;
        if rect.is_empty() || clip.is_empty() {
            return Ok(());
        }
        let glyphs = labels.layout(
            node,
            row,
            text,
            rect.size().map(|px| px / glyph_size),
            wrap,
            node.text_format.in_ems(font_size),
        );
        let count = row.map_or(glyphs.len(), |_| {
            glyphs.len().min(crate::MAX_GAMEPLAY_TEXT_BYTES)
        });
        for layer in layers {
            for glyph in &glyphs[..count] {
                let area = Rect {
                    min: std::array::from_fn(|axis| rect.min[axis] + glyph.min[axis] * glyph_size),
                    max: std::array::from_fn(|axis| rect.min[axis] + glyph.max[axis] * glyph_size),
                };
                if glyph.source == zeph_text::GlyphSource::Project {
                    let id = node
                        .typeface
                        .as_ref()
                        .expect("project glyph has a typeface");
                    images.push_glyph(item, id, area, clip, self.size, layer, glyph.texels)?;
                } else {
                    self.glyph(area, clip, layer, glyph.texels)?;
                }
            }
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Each list uses resolved widget state, both text resources and the assigned depth interval"
    )]
    pub(super) fn item_list(
        &mut self,
        ui: &Ui,
        item: &Item,
        node: &Node,
        rows: ItemRows<'_>,
        images: &mut images::Paint,
        labels: &mut Labels,
        depth: f32,
        step: f32,
    ) -> Result<()> {
        let scale = ui.scale();
        let show_icons = matches!(
            node.kind,
            Widget::ItemList {
                show_icons: true,
                ..
            }
        );
        let shaped = node.uses_proportional_text() && labels.is_shaped();
        self.quad(rows.bounds, rows.bounds, depth, PANEL, None)?;
        for (slot, entry) in rows.visible.iter().enumerate() {
            let index = rows.first + slot;
            let mut fill = rows.content_row_bounds(slot, scale);
            fill.max[1] -= scale;
            let clip = fill.intersect(rows.bounds);
            if clip.is_empty() {
                continue;
            }
            let active = ui.focus() == Some(item.id) && rows.active == index;
            let (background, foreground) =
                row_colors(item.enabled, active, rows.selected == Some(index));
            self.quad(fill, clip, depth + step * 0.25, background, None)?;
            let glyph_size =
                (node.resolved_font_size(labels.is_shaped()) * scale).min(fill.size()[1]);
            let mut rect = fill;
            rect.min[0] += 8.0 * scale;
            rect.min[1] += (fill.size()[1] - glyph_size) * 0.5;
            let clip = if show_icons {
                let edge = (24.0 * scale)
                    .min(fill.size()[1] - 4.0 * scale)
                    .min(rect.size()[0] * 0.4)
                    .max(0.0);
                if edge > 0.0 {
                    let top = f32::midpoint(fill.min[1], fill.max[1]) - edge * 0.5;
                    let icon = Rect {
                        min: [rect.min[0], top],
                        max: [rect.min[0] + edge, top + edge],
                    };
                    if let Some(id) = entry.icon.as_deref() {
                        images.push_item_icon(id, icon, clip, self.size, depth + step * 0.5)?;
                    }
                    rect.min[0] = (icon.max[0] + 8.0 * scale).min(rect.max[0]);
                }
                Rect {
                    min: [clip.min[0].max(rect.min[0]), clip.min[1]],
                    ..clip
                }
            } else {
                clip
            };
            if rect.is_empty() || clip.is_empty() {
                continue;
            }
            let layers = text_effects::layers(node.text_effects, depth, step, foreground, scale);
            if shaped {
                self.shaped_caption(
                    item,
                    node,
                    &entry.label,
                    Caption {
                        rect,
                        clip,
                        font_size: glyph_size / scale,
                        glyph_size,
                        wrap: false,
                    },
                    Some(slot),
                    labels,
                    images,
                    layers,
                )?;
            } else {
                let advance = (glyph_size + node.text_format.letter_spacing * scale).max(0.0);
                let text_width =
                    (entry.label.len().saturating_sub(1) as f32) * advance + glyph_size;
                let mut origin = rect.min;
                origin[0] += node
                    .text_format
                    .alignment
                    .layout()
                    .offset(rect.size()[0] - text_width, false);
                for layer in layers {
                    self.bitmap_text(&entry.label, origin, (glyph_size, advance), clip, layer)?;
                }
            }
        }
        if let Some(bar) = rows.scrollbar(scale) {
            self.quad(bar.track, bar.clip, depth + step * 0.25, TRACK, None)?;
            self.quad(bar.thumb, bar.clip, depth + step * 0.5, MUTED, None)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_scroll_budget_reserves_named_style_layers_for_every_visible_row() -> Result<()> {
        let mut document = Document::from_json(
            br#"{
            "schema_version":3,"startup_layer":"inventory",
            "layers":[{"layer":"inventory"}],"nodes":[
                {"id":1,"layer":"inventory","kind":{"type":"item_list","rows":8,
                    "variable":"inventory"}}
            ]}"#,
        )?;
        validate_budget(&document, |_| 0)?;
        let style = zeph_ui::TextStyle {
            font: zeph_ui::TextFace::Proportional,
            font_size: Some(18.0),
            text_effects: zeph_ui::TextEffects {
                shadow: Some(zeph_ui::TextShadow::default()),
                ..Default::default()
            },
            ..Default::default()
        };
        document.text_styles.insert("inventory-row".into(), style);
        document.nodes[0].text_style = Some("inventory-row".into());
        assert!(validate_budget(&document, |_| 0).is_err());
        let Widget::ItemList { rows, .. } = &mut document.nodes[0].kind else {
            unreachable!()
        };
        *rows = 4;
        validate_budget(&document, |_| 0)?;
        Ok(())
    }
}
