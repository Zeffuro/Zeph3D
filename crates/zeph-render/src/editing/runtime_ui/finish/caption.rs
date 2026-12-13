use zeph_ui::{Layer, Rect, Widget, WidgetId, menu::Menu};

use super::{Project, Scene, goal_messages};

impl Project {
    /// Check both goal captions in the authored HUD without changing the active page.
    pub fn goal_caption_may_clip(
        &self,
        scene: &Scene,
        widget: WidgetId,
        offers_restart: bool,
        extent: [f32; 2],
        insets: [f32; 4],
    ) -> Option<bool> {
        let document = self.runtime_ui(scene.runtime_ui_id()?)?;
        let mut menu = Menu::new(document.clone()).ok()?;
        menu.set_preview(Some((Layer::Hud, insets)));
        menu.layout(extent, [0.0; 4]).ok()?;
        let ui = menu.ui();
        let Some(item) = ui
            .items()
            .iter()
            .find(|item| item.id == widget && item.layer == Layer::Hud)
        else {
            return fully_clipped(document, widget);
        };
        let node = &ui.document().nodes[item.node_index];
        if node.kind != Widget::Label {
            return None;
        }

        let scale = ui.scale();
        let shaped = scene.uses_shaped_ui_font();
        let font_size = node.resolved_font_size(shaped);
        let size = font_size * scale;
        let [width, height] = item.rect.size();
        let top = item.rect.min[1] + ((height - size) * 0.5).max(0.0);
        let left = item.rect.min[0];
        let clip = item.rect.intersect(item.clip);
        let messages = goal_messages(offers_restart);
        if node.uses_proportional_text() && shaped {
            let face = match &node.typeface {
                Some(id) => Some(self.ui_typefaces.get(id)?.layout.as_ref()),
                None => None,
            };
            let format = node.text_format.in_ems(font_size);
            let bounds = [width / size, (item.rect.max[1] - top) / size];
            return Some(messages.iter().any(|text| {
                zeph_text::layout_formatted(text, bounds, false, face, format)
                    .iter()
                    .any(|glyph| {
                        let corner = |[x, y]: [f32; 2]| [left + x * size, top + y * size];
                        outside(clip, corner(glyph.min), corner(glyph.max))
                    })
            }));
        }
        Some(messages.iter().any(|text| {
            let (_, span) = node.text_format.bitmap_metrics(text.len(), size, scale);
            let x = left
                + node
                    .text_format
                    .alignment
                    .layout()
                    .offset(width - span, false);
            outside(clip, [x, top], [x + span, top + size])
        }))
    }
}

// Layout omits a label with no visible area. A hidden or scrolled branch can also omit it.
fn fully_clipped(document: &zeph_ui::Document, widget: WidgetId) -> Option<bool> {
    let find = |id| document.nodes.iter().find(|node| node.id == id);
    let mut node = find(widget)?;
    if node.kind != Widget::Label {
        return None;
    }
    loop {
        if node.hidden || node.visible_if.is_some() || node.layout.scroll_y {
            return None;
        }
        let Some(parent) = node.parent else {
            return (node.layer.unwrap_or_default() == Layer::Hud).then_some(true);
        };
        node = find(parent)?;
    }
}

fn outside(clip: Rect, min: [f32; 2], max: [f32; 2]) -> bool {
    (0..2).any(|axis| min[axis] < clip.min[axis] - 0.001 || max[axis] > clip.max[axis] + 0.001)
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use serde_json::json;

    use super::*;

    fn project() -> Result<Project> {
        let manifest = json!({
            "version":1,"title":"Trial","default_scene":"level",
            "scenes":[{"id":"level","title":"Trail","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}}],
            "default_runtime_ui":{"document":"ui/hud","font":"texture/shaped-ui-font","shaped_font":true},
            "runtime_ui_overrides":{"ui/hud":{
                "schema_version":3,"reference_resolution":[960,600],
                "text_styles":{"hint":{"font":"proportional","font_size":14}},
                "nodes":[
                    {"id":1,"layer":"hud","kind":{"type":"label"},"text":"Short"},
                    {"id":2,"layer":"hud","kind":{"type":"label"},"layout":{"size":[300,24]}},
                    {"id":3,"layer":"hud","kind":{"type":"label"},"layout":{"size":[312,24]}},
                    {"id":4,"layer":"hud","kind":{"type":"label"},"text_style":"hint"},
                    {"id":5,"layer":"hud","kind":{"type":"label"},"text_style":"hint","layout":{"size":[60,24]}},
                    {"id":6,"layer":"hud","kind":{"type":"panel"},"layout":{"size":[312,32],"clip":true}},
                    {"id":7,"parent":6,"kind":{"type":"label"},"layout":{"size":[312,24],"offset":[24,0]}},
                    {"id":8,"layer":"hud","kind":{"type":"label"},"layout":{"size":[312,24]},
                        "text_format":{"letter_spacing":1}},
                    {"id":9,"layer":"hud","kind":{"type":"label"},"layout":{"size":[312,8]}},
                    {"id":10,"layer":"hud","kind":{"type":"label"},"layout":{"anchor":["stretch","start"]}},
                    {"id":11,"layer":"hud","kind":{"type":"label"},"layout":{"size":[400,24],"offset":[-20,0]},
                        "text_format":{"alignment":"end"}},
                    {"id":12,"layer":"hud","kind":{"type":"label"},"layout":{"size":[400,24],"offset":[-20,0]}},
                    {"id":13,"parent":6,"kind":{"type":"label"},"layout":{"size":[312,24],"offset":[330,0]}},
                    {"id":14,"layer":"hud","kind":{"type":"panel"},"hidden":true},
                    {"id":15,"parent":14,"kind":{"type":"label"}},
                    {"id":16,"layer":"pause","kind":{"type":"label"}},
                    {"id":17,"layer":"hud","kind":{"type":"panel"},"layout":{"size":[312,32]}},
                    {"id":18,"parent":17,"kind":{"type":"label"},"layout":{"size":[312,24],"offset":[24,0]}}
                ]
            }}
        });
        Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())
    }

    #[test]
    fn goal_caption_checks_the_real_completion_message_and_font() -> Result<()> {
        let project = project()?;
        let scene = &project.scenes[0];
        for extent in [[960.0, 600.0], [800.0, 500.0], [1440.0, 900.0]] {
            let check = |widget, restart| {
                project.goal_caption_may_clip(scene, widget, restart, extent, [0.0; 4])
            };
            assert_eq!(check(1, false), Some(true));
            assert_eq!(check(2, false), Some(false));
            assert_eq!(check(2, true), Some(true));
            assert_eq!(check(3, true), Some(false));
            assert_eq!(check(4, true), Some(false));
            assert_eq!(check(5, true), Some(true));
            assert_eq!(check(8, false), Some(true));
            assert_eq!(check(9, false), Some(true));
        }
        Ok(())
    }

    #[test]
    fn goal_caption_respects_parent_clip_safe_area_and_alignment() -> Result<()> {
        let project = project()?;
        let scene = &project.scenes[0];
        let check = |widget, inset| {
            project.goal_caption_may_clip(
                scene,
                widget,
                true,
                [960.0, 600.0],
                [0.0, 0.0, inset, 0.0],
            )
        };
        assert_eq!(check(6, 0.0), None);
        assert_eq!(check(7, 0.0), Some(true));
        assert_eq!(check(10, 0.0), Some(false));
        assert_eq!(check(10, 700.0), Some(true));
        assert_eq!(check(11, 0.0), Some(false));
        assert_eq!(check(12, 0.0), Some(true));
        assert_eq!(check(13, 0.0), Some(true));
        assert_eq!(check(15, 0.0), None);
        assert_eq!(check(16, 0.0), None);
        assert_eq!(check(18, 0.0), Some(false));
        Ok(())
    }
}
