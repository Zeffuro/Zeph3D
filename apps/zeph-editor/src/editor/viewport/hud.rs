use eframe::egui::{Rect, Vec2, vec2};

use super::Editor;

impl Editor {
    pub(super) fn scene_hud(&self, image: Rect) -> impl Iterator<Item = Rect> + Clone + '_ {
        let hud = self
            .active_scene_renderer()
            .and_then(zeph_render::SceneRenderer::menu)
            .filter(|_| !self.scene_ui_hidden())
            .map(|menu| menu.ui());
        let extent = self.preview_extent();
        painted_rects(hud, image, vec2(extent.width as f32, extent.height as f32))
    }
}

pub(super) fn painted_rects(
    hud: Option<&zeph_ui::Ui>,
    image: Rect,
    size: Vec2,
) -> impl Iterator<Item = Rect> + Clone + '_ {
    let scale = image.size() / size;
    hud.into_iter().flat_map(move |ui| {
        ui.items().iter().filter_map(move |item| {
            let node = &ui.document().nodes[item.node_index];
            let mut bounds = item.rect.intersect(item.clip);
            if node.image.is_none() && node.text.is_empty() {
                match node.kind {
                    zeph_ui::Widget::Label | zeph_ui::Widget::ShapedLabel { .. } => return None,
                    zeph_ui::Widget::Panel if node.style == "container" => {
                        let panel = ui.scroll_panel(item.id)?;
                        panel.thumb(ui.scale())?;
                        bounds = bounds.intersect(panel.track);
                    }
                    _ => {}
                }
            }
            if bounds.is_empty() {
                return None;
            }
            let point = |[x, y]: [f32; 2]| image.min + vec2(x, y) * scale;
            Some(Rect::from_min_max(point(bounds.min), point(bounds.max)))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_labels_and_scroll_containers_only_reserve_a_visible_scrollbar() -> anyhow::Result<()> {
        let doc = zeph_ui::Document::from_json(
            br#"{"schema_version":3,"nodes":[
            {"id":1,"layer":"hud","kind":{"type":"panel"},"style":"container",
              "layout":{"flow":"column","scroll_y":true,"size":[300,100]}},
            {"id":2,"parent":1,"kind":{"type":"label"},"layout":{"size":[220,80]}},
            {"id":3,"parent":1,"kind":{"type":"label"},"layout":{"size":[220,80]}}
        ]}"#,
        )?;
        let mut ui = zeph_ui::Ui::new(doc)?;
        let size = vec2(960.0, 600.0);
        ui.layout(size.into(), 1.0, [0.0; 4])?;
        let image = Rect::from_min_size(eframe::egui::pos2(25.0, 12.0), size * 0.5);
        let panel = ui.scroll_panel(1).unwrap();
        assert!(panel.thumb(ui.scale()).is_some());
        let track = Rect::from_min_max(
            image.min + Vec2::from(panel.track.min) * 0.5,
            image.min + Vec2::from(panel.track.max) * 0.5,
        );
        assert_eq!(
            painted_rects(Some(&ui), image, size).collect::<Vec<_>>(),
            [track]
        );
        ui.set_hidden(3, true)?;
        ui.layout(size.into(), 1.0, [0.0; 4])?;
        assert_eq!(painted_rects(Some(&ui), image, size).count(), 0);
        Ok(())
    }
}
