use crate::{PreviewScrollDrag, PreviewScrollState};

use super::Menu;

impl Menu {
    /// Applies a design-only snapshot after the next authoring layout measures scroll limits.
    pub fn set_preview_scroll(&mut self, state: PreviewScrollState) {
        if self.authoring_preview.is_some() {
            self.preview_scroll = Some(state);
        }
    }

    pub fn preview_scroll_state(&self) -> PreviewScrollState {
        self.ui.preview_scroll_offsets()
    }

    /// Points use preview pixels. Each positive row scrolls down 28 logical units.
    /// An overflowing panel owns the wheel at its limits.
    pub fn scroll_preview(&mut self, point: [f32; 2], rows: f32) -> bool {
        if !self.laid_out_preview() || !rows.is_finite() {
            return false;
        }
        let Some(panel) = self.ui.scroll_panel_at(point) else {
            return false;
        };
        self.keep_runtime_scroll();
        self.ui.wheel_preview_panel(panel, rows);
        true
    }

    /// Presses the track or its thumb, seeking immediately for presses outside the thumb.
    pub fn begin_preview_scrollbar_drag(&mut self, point: [f32; 2]) -> Option<PreviewScrollDrag> {
        if !self.laid_out_preview() {
            return None;
        }
        let panel = self.ui.preview_scrollbar_at(point)?;
        self.keep_runtime_scroll();
        Some(self.ui.preview_scrollbar_press(panel, point))
    }

    pub fn drag_preview_scrollbar(
        &mut self,
        drag: &mut PreviewScrollDrag,
        point: [f32; 2],
    ) -> bool {
        self.laid_out_preview()
            && point.into_iter().all(f32::is_finite)
            && self.ui.preview_scrollbar_drag(drag, point)
    }

    pub(super) fn keep_runtime_scroll(&mut self) {
        self.runtime_scroll
            .get_or_insert_with(|| self.ui.preview_scroll_offsets());
    }

    fn laid_out_preview(&self) -> bool {
        self.preview_scroll.is_none()
            && self.ui.sections.preview.is_some()
            && self
                .authoring_preview
                .is_some_and(|(layer, _)| layer == self.ui.layer())
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;

    use crate::{Document, Layer, menu::Command};

    use super::*;

    const SIZE: [f32; 2] = [300.0, 120.0];
    const INSETS: [f32; 4] = [0.0; 4];

    fn document() -> Result<Document> {
        Document::from_json(
            br#"{
                "schema_version": 1,
                "nodes": [
                    {"id": 1, "layout": {"flow": "column", "scroll_y": true}},
                    {"id": 2, "parent": 1, "kind": {"type": "button", "intent": "pause"}},
                    {"id": 3, "parent": 1, "kind": {"type": "button", "intent": "pause"}},
                    {"id": 4, "parent": 1, "kind": {"type": "button", "intent": "pause"}},
                    {"id": 5, "parent": 1, "kind": {"type": "button", "intent": "pause"}},
                    {"id": 6, "parent": 1, "kind": {"type": "button", "intent": "pause"}},
                    {"id": 7, "parent": 1, "kind": {"type": "button", "intent": "pause"}}
                ]
            }"#,
        )
    }

    fn begin(menu: &mut Menu, scroll: PreviewScrollState) -> Result<()> {
        menu.set_preview(Some((Layer::Hud, INSETS)));
        menu.set_preview_scroll(scroll);
        menu.layout(SIZE, INSETS)
    }

    #[test]
    fn authoring_scroll_state_reproduces_runtime_geometry_without_changing_runtime() -> Result<()> {
        let document = document()?;
        let mut menu = Menu::new(document.clone())?;
        menu.layout(SIZE, INSETS)?;
        assert!(menu.command(Command::Scroll {
            position: [20.0, 20.0],
            rows: 1.0,
        })?);
        assert_eq!(menu.ui().scroll_panel(1).unwrap().offset, 28.0);
        assert!(!menu.scroll_preview([20.0, 20.0], 1.0));

        begin(&mut menu, PreviewScrollState::default())?;
        assert_eq!(menu.ui().hit_test([20.0, 20.0]), Some(2));
        assert!(menu.scroll_preview([20.0, 20.0], 10.0));
        assert_eq!(menu.ui().scroll_panel(1).unwrap().offset, 96.0);
        assert!(menu.scroll_preview([20.0, 20.0], 10.0));
        assert!(!menu.scroll_preview([-1.0, 20.0], 1.0));
        assert!(!menu.scroll_preview([20.0, 20.0], f32::NAN));
        assert_eq!(menu.ui().hit_test([20.0, 20.0]), Some(5));
        assert_eq!(menu.ui().hit_test([20.0, 119.0]), Some(7));
        assert_eq!(menu.ui().hit_test([20.0, 120.0]), None);
        assert_eq!(menu.ui().document(), &document);

        let state = menu.preview_scroll_state();
        let mut painter = Menu::new(document.clone())?;
        begin(&mut painter, state)?;
        assert_eq!(painter.ui().items(), menu.ui().items());
        assert_eq!(painter.ui().scroll_panel(1).unwrap().offset, 96.0);
        painter.layout([300.0, 200.0], INSETS)?;
        assert_eq!(painter.ui().scroll_panel(1).unwrap().offset, 16.0);
        painter.layout([300.0, 220.0], INSETS)?;
        assert_eq!(
            painter.preview_scroll_state(),
            PreviewScrollState::default()
        );
        assert!(!painter.scroll_preview([20.0, 20.0], 1.0));

        menu.set_preview(None);
        menu.layout(SIZE, INSETS)?;
        assert_eq!(menu.ui().scroll_panel(1).unwrap().offset, 28.0);
        Ok(())
    }

    #[test]
    fn authoring_scrollbar_track_seeks_and_drag_never_activates_a_widget() -> Result<()> {
        let mut menu = Menu::new(document()?)?;
        begin(&mut menu, PreviewScrollState::default())?;
        assert!(menu.begin_preview_scrollbar_drag([20.0, 20.0]).is_none());
        let mut drag = menu.begin_preview_scrollbar_drag([295.0, 110.0]).unwrap();
        assert_eq!(menu.ui().scroll_panel(1).unwrap().offset, 96.0);
        assert!(menu.drag_preview_scrollbar(&mut drag, [295.0, 0.0]));
        assert_eq!(menu.ui().scroll_panel(1).unwrap().offset, 0.0);
        assert!(!menu.drag_preview_scrollbar(&mut drag, [295.0, -20.0]));
        assert!(menu.ui().hover().is_none());
        assert!(!menu.is_paused());
        menu.set_preview(None);
        assert!(!menu.drag_preview_scrollbar(&mut drag, [295.0, 10.0]));
        Ok(())
    }

    #[test]
    fn authoring_scroll_preserves_offscreen_nested_offsets_and_prunes_retyped_panels() -> Result<()>
    {
        let mut document = Document::from_json(
            br#"{
                "schema_version": 1,
                "nodes": [
                    {"id": 1, "layout": {"flow": "column", "scroll_y": true}},
                    {"id": 2, "parent": 1, "kind": {"type": "label"}, "layout": {"size": [240, 24]}},
                    {"id": 3, "parent": 1, "layout": {"flow": "column", "scroll_y": true, "size": [240, 60]}},
                    {"id": 4, "parent": 3, "kind": {"type": "button", "intent": "pause"}},
                    {"id": 5, "parent": 3, "kind": {"type": "button", "intent": "pause"}},
                    {"id": 6, "parent": 3, "kind": {"type": "button", "intent": "pause"}},
                    {"id": 7, "parent": 1, "kind": {"type": "label"}, "layout": {"size": [240, 160]}}
                ]
            }"#,
        )?;
        let mut menu = Menu::new(document.clone())?;
        begin(&mut menu, PreviewScrollState::default())?;
        assert!(menu.scroll_preview([20.0, 33.0], 3.0));
        assert_eq!(menu.ui().scroll_panel(3).unwrap().offset, 48.0);
        assert_eq!(menu.ui().scroll_panel(1).unwrap().offset, 36.0);
        assert!(menu.scroll_preview([295.0, 60.0], 20.0));
        assert!(!menu.ui().items().iter().any(|item| item.id == 3));
        let offscreen = menu.preview_scroll_state();

        let mut restored = Menu::new(document.clone())?;
        begin(&mut restored, offscreen.clone())?;
        assert!(restored.scroll_preview([295.0, 60.0], -20.0));
        assert_eq!(restored.ui().scroll_panel(3).unwrap().offset, 48.0);
        assert_eq!(restored.ui().hit_test([20.0, 33.0]), Some(5));

        document.nodes[2].layout.scroll_y = false;
        let mut retyped = Menu::new(document.clone())?;
        begin(&mut retyped, offscreen.clone())?;
        assert!(retyped.ui().scroll_panel(3).is_none());
        let pruned = retyped.preview_scroll_state();
        assert_ne!(pruned, offscreen);
        document.nodes[2].layout.scroll_y = true;
        let mut restored = Menu::new(document)?;
        begin(&mut restored, pruned)?;
        assert!(restored.scroll_preview([295.0, 60.0], -20.0));
        assert_eq!(restored.ui().scroll_panel(3).unwrap().offset, 0.0);
        Ok(())
    }
}
