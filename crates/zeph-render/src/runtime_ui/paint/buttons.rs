use anyhow::Result;
use zeph_ui::{ButtonFills, Item, Rect, Ui};

use super::Batch;

pub(super) fn paint(
    batch: &mut Batch<'_>,
    ui: &Ui,
    item: &Item,
    fills: &ButtonFills,
    (depth, depth_step): (f32, f32),
) -> Result<()> {
    let fill = if !item.enabled {
        fills.disabled
    } else if ui.button_pressed(item.id) {
        fills.pressed
    } else if ui.focus() == Some(item.id) {
        fills.focus
    } else if ui.hover() == Some(item.id) {
        fills.hover
    } else {
        fills.normal
    };
    let rgba = |[r, g, b]: [f32; 3]| [r, g, b, 1.0];
    let [width, height] = item.rect.size();
    let width = (fills.frame.width * ui.scale()).min(width.min(height) * 0.25);
    if width == 0.0 {
        return batch.quad(item.rect, item.clip, depth, rgba(fill), None);
    }
    batch.quad(item.rect, item.clip, depth, rgba(fills.frame.color), None)?;
    let inner = Rect {
        min: item.rect.min.map(|edge| edge + width),
        max: item.rect.max.map(|edge| edge - width),
    };
    batch.quad(
        inner,
        item.clip,
        depth + depth_step * 0.25,
        rgba(fill),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_VERTICES, QUAD_VERTICES, validate_budget};
    use super::*;

    #[test]
    fn button_appearance_reserves_a_second_quad_only_when_the_frame_is_visible() -> Result<()> {
        let mut document = zeph_ui::Document::from_json(
            br#"{
                "schema_version":3,
                "button_appearances":{"menu":{}},
                "nodes":[{"id":1,"kind":{"type":"button","intent":"pause"}}]
            }"#,
        )?;
        let world = MAX_VERTICES - QUAD_VERTICES;
        validate_budget(&document, world, |_| 0)?;
        document.nodes[0].button_appearance = Some("menu".into());
        validate_budget(&document, world, |_| 0)?;
        document
            .button_appearances
            .get_mut("menu")
            .unwrap()
            .fills
            .frame
            .width = 1.0;
        assert!(validate_budget(&document, world, |_| 0).is_err());
        validate_budget(&document, world - QUAD_VERTICES, |_| 0)
    }
}
