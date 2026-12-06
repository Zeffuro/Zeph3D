use anyhow::Result;
use eframe::egui;
use zeph_render::editing::{EditCommand, RuntimeUiEdit};
use zeph_ui::{Anchor, Document, Flow, Layout, Node, WidgetId};

#[cfg(test)]
use super::document_for_scene;
use super::preview::{PreviewInspection, PreviewItem};
use super::{WidgetSelection, attached_document, scene_startup_page};
use crate::editor::Editor;

mod asset_drop;

const BUTTON: egui::PointerButton = egui::PointerButton::Primary;

pub(super) struct Drag {
    selection: WidgetSelection,
    viewport: egui::Rect,
    origin: egui::Pos2,
    widget: egui::Rect,
    points_per_unit: egui::Vec2,
    layout: Layout,
    operation: Operation,
}

enum Operation {
    Move,
    Resize {
        node: Box<Node>,
        slot: zeph_ui::Rect,
        dimensions: [f32; 2],
        scale: f32,
        cursor: egui::CursorIcon,
    },
}

impl Drag {
    fn new(
        selection: WidgetSelection,
        viewport: egui::Rect,
        origin: egui::Pos2,
        item: &PreviewItem,
        inspection: &PreviewInspection,
        layout: Layout,
        operation: Operation,
    ) -> Self {
        let dimensions = inspection.settings.dimensions();
        let to_points = viewport.size() / egui::vec2(dimensions[0], dimensions[1]);
        Self {
            selection,
            viewport,
            origin,
            widget: canvas_rect(viewport, dimensions, item.bounds),
            points_per_unit: to_points * inspection.scale,
            layout,
            operation,
        }
    }

    fn at(&self, pointer: egui::Pos2) -> (Layout, egui::Rect) {
        let delta = (pointer - self.origin) / self.points_per_unit;
        if let Operation::Resize {
            node,
            slot,
            dimensions,
            scale,
            ..
        } = &self.operation
        {
            let (layout, bounds) = node.resize_overlay(*slot, *scale, [delta.x, delta.y]);
            return (layout, canvas_rect(self.viewport, *dimensions, bounds));
        }
        let mut layout = self.layout;
        for (offset, movement) in layout.offset.iter_mut().zip([delta.x, delta.y]) {
            if movement != 0.0 {
                *offset = (*offset + movement).clamp(-Layout::MAX_OFFSET, Layout::MAX_OFFSET);
            }
        }
        let [x, y] = layout.offset;
        let [left, top] = self.layout.offset;
        let target = self
            .widget
            .translate(egui::vec2(x - left, y - top) * self.points_per_unit);
        (layout, target)
    }

    fn paint(&self, ui: &egui::Ui, target: egui::Rect) {
        let painter = ui.painter().with_clip_rect(self.viewport);
        let color = super::super::theme::accent(ui);
        painter.rect_filled(target, 0.0, color.gamma_multiply(0.13));
        painter.rect_stroke(target, 0.0, (2.0, color), egui::StrokeKind::Inside);
        let cursor = match self.operation {
            Operation::Move => egui::CursorIcon::Grabbing,
            Operation::Resize { cursor, .. } => cursor,
        };
        ui.ctx().set_cursor_icon(cursor);
    }
}

fn freely_placed(document: &Document, widget: &Node) -> bool {
    widget.parent.is_none_or(|parent| {
        document
            .nodes
            .iter()
            .any(|node| node.id == parent && node.layout.flow == Flow::Overlay)
    })
}

struct ResizeHandle<'a> {
    node: &'a Node,
    item: &'a PreviewItem,
    visual: egui::Rect,
    hit: egui::Rect,
    cursor: egui::CursorIcon,
}

impl<'a> ResizeHandle<'a> {
    fn selected(
        document: &'a Document,
        inspection: &'a PreviewInspection,
        selected: Option<WidgetId>,
        viewport: egui::Rect,
    ) -> Option<Self> {
        let id = selected?;
        let node = document.nodes.iter().find(|node| node.id == id)?;
        if !freely_placed(document, node) {
            return None;
        }
        let item = inspection.items.iter().find(|item| item.id == id)?;
        let dimensions = inspection.settings.dimensions();
        let bounds = canvas_rect(viewport, dimensions, item.bounds);
        let clip = canvas_rect(viewport, dimensions, item.clip).intersect(viewport);
        let [horizontal, vertical] = node.overlay_resize_axes();
        let [left, top] = node.layout.anchor.map(|anchor| anchor == Anchor::End);
        let cursor = match [horizontal, vertical] {
            [true, true] if left == top => egui::CursorIcon::ResizeNwSe,
            [true, true] => egui::CursorIcon::ResizeNeSw,
            [true, false] => egui::CursorIcon::ResizeHorizontal,
            [false, true] => egui::CursorIcon::ResizeVertical,
            [false, false] => return None,
        };
        let center = egui::pos2(
            match (horizontal, left) {
                (true, true) => bounds.left(),
                (true, false) => bounds.right(),
                _ => bounds.center().x,
            },
            match (vertical, top) {
                (true, true) => bounds.top(),
                (true, false) => bounds.bottom(),
                _ => bounds.center().y,
            },
        );
        if !clip.contains(center) || !bounds.is_positive() {
            return None;
        }
        let visual = egui::Rect::from_center_size(center, egui::Vec2::splat(8.0)).intersect(clip);
        let hit = visual.expand(3.0).intersect(clip);
        Some(Self {
            node,
            item,
            visual,
            hit,
            cursor,
        })
    }
}

pub(super) fn paint_resize_handle(
    ui: &egui::Ui,
    viewport: egui::Rect,
    document: &Document,
    inspection: &PreviewInspection,
    selected: Option<WidgetId>,
) {
    if let Some(handle) = ResizeHandle::selected(document, inspection, selected, viewport) {
        ui.painter()
            .rect_filled(handle.visual, 1.0, super::super::theme::accent(ui));
        if ui.input(|input| {
            !input.pointer.button_down(egui::PointerButton::Middle)
                && input.pointer.hover_pos().is_some_and(|point| {
                    ui.clip_rect().contains(point) && handle.hit.contains(point)
                })
        }) {
            ui.ctx().set_cursor_icon(handle.cursor);
        }
    }
}

impl Editor {
    pub(in crate::editor) fn cancel_ui_canvas_drag(&mut self) {
        self.ui_authoring.canvas_drag = None;
    }

    pub(in crate::editor) fn interact_ui_canvas(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        canvas: egui::Rect,
    ) -> Result<()> {
        if response.enabled() && self.interact_canvas_image_file_drop(ui, canvas)? {
            return Ok(());
        }
        let suspended = ui.input(|input| !input.focused || input.key_pressed(egui::Key::Escape));
        if suspended || !response.enabled() || self.session.has_active_transaction() {
            self.cancel_ui_canvas_drag();
            return Ok(());
        }
        if self.interact_canvas_texture_drop(ui, response, canvas)? {
            return Ok(());
        }
        if response.drag_started_by(BUTTON)
            && let Some(origin) = ui.input(|input| input.pointer.press_origin())
            && canvas.intersect(ui.clip_rect()).contains(origin)
            && self.finish_ui_widget_input(ui.ctx())
        {
            self.begin_ui_canvas_drag(canvas, origin)?;
        }
        if let Some(drag) = self.ui_authoring.canvas_drag.take() {
            if canvas != drag.viewport
                || self.selected_ui_widget() != Some(&drag.selection)
                || !(response.dragged_by(BUTTON) || response.drag_stopped_by(BUTTON))
            {
                return Ok(());
            }
            if let Some(pointer) = response.interact_pointer_pos() {
                let (layout, target) = drag.at(pointer);
                if response.drag_stopped_by(BUTTON) {
                    if layout != drag.layout {
                        self.apply_edit(EditCommand::EditRuntimeUi {
                            document: drag.selection.document,
                            operation: RuntimeUiEdit::SetLayout {
                                widget: drag.selection.widget,
                                layout,
                            },
                        })?;
                    }
                    return Ok(());
                }
                drag.paint(ui, target);
            }
            self.ui_authoring.canvas_drag = Some(drag);
        } else if response.clicked_by(BUTTON)
            && let Some(point) = response.interact_pointer_pos()
            && canvas.intersect(ui.clip_rect()).contains(point)
            && let Some(settings) = self.runtime_ui_preview()
            && !self.ui_resize_hit(canvas, point)?
            && self.finish_ui_widget_input(ui.ctx())
        {
            self.pick_ui_widget(canvas_point(canvas, point, settings.dimensions()))?;
            ui.ctx().request_repaint();
        }
        Ok(())
    }

    pub(super) fn ui_resize_hit(
        &mut self,
        viewport: egui::Rect,
        point: egui::Pos2,
    ) -> Result<bool> {
        let Some((scene, id, document)) = attached_document(&self.session, &self.selected) else {
            return Ok(false);
        };
        let selected = self
            .ui_authoring
            .selection
            .as_ref()
            .filter(|selection| &selection.document == id)
            .map(|selection| selection.widget);
        let preview =
            self.ui_authoring
                .preview(id, document, scene_startup_page(scene, document))?;
        Ok(
            ResizeHandle::selected(document, preview, selected, viewport)
                .is_some_and(|handle| handle.hit.contains(point)),
        )
    }

    fn begin_ui_canvas_drag(&mut self, viewport: egui::Rect, origin: egui::Pos2) -> Result<()> {
        let Some((scene, id, document)) = attached_document(&self.session, &self.selected) else {
            return Ok(());
        };
        if let Some(draft) = &self.ui_authoring.draft
            && !draft.value.same_authored_values(&draft.original)
        {
            self.status = "Apply or revert the widget properties before dragging".into();
            return Ok(());
        }
        let selected = self
            .ui_authoring
            .selection
            .clone()
            .filter(|selection| &selection.document == id);
        let inspection =
            self.ui_authoring
                .preview(id, document, scene_startup_page(scene, document))?;
        let dimensions = inspection.settings.dimensions();
        if let Some(selection) = selected
            && let Some(handle) =
                ResizeHandle::selected(document, inspection, Some(selection.widget), viewport)
            && handle.hit.contains(origin)
        {
            self.ui_authoring.canvas_drag = Some(Drag::new(
                selection,
                viewport,
                origin,
                handle.item,
                inspection,
                handle.node.layout,
                Operation::Resize {
                    node: Box::new(handle.node.clone()),
                    slot: handle.item.slot,
                    dimensions,
                    scale: inspection.scale,
                    cursor: handle.cursor,
                },
            ));
            return Ok(());
        }
        let selection = inspection
            .widget_at(canvas_point(viewport, origin, dimensions))
            .map(|widget| WidgetSelection {
                document: id.clone(),
                widget,
            });
        let hit = selection.as_ref().and_then(|selection| {
            let item = inspection
                .items
                .iter()
                .find(|item| item.id == selection.widget)?;
            let node = document
                .nodes
                .iter()
                .find(|node| node.id == selection.widget)?;
            freely_placed(document, node).then(|| {
                Drag::new(
                    selection.clone(),
                    viewport,
                    origin,
                    item,
                    inspection,
                    node.layout,
                    Operation::Move,
                )
            })
        });
        if let Some(selection) = selection {
            self.select_canvas_widget(Some(selection))?;
            self.ui_authoring.canvas_drag = hit;
        }
        Ok(())
    }
}

pub(super) fn canvas_rect(
    viewport: egui::Rect,
    [width, height]: [f32; 2],
    bounds: zeph_ui::Rect,
) -> egui::Rect {
    let scale = viewport.size() / egui::vec2(width, height);
    let point = |[x, y]: [f32; 2]| viewport.min + egui::vec2(x, y) * scale;
    egui::Rect::from_min_max(point(bounds.min), point(bounds.max))
}

pub(super) fn canvas_point(
    rect: egui::Rect,
    point: egui::Pos2,
    [width, height]: [f32; 2],
) -> [f32; 2] {
    let relative = (point - rect.min) / rect.size();
    [relative.x * width, relative.y * height]
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_render::editing::EditSession;

    use super::*;
    use crate::editor::ui_authoring::PreviewSettings;

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: BUTTON,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn escape() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn canvas_drag_moves_and_resizes_anchored_widgets_without_rearranging_flow() -> Result<()> {
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut editor = Editor::from_session(EditSession::load(&project)?, &project, None);
        editor.select("runtime-ui".into());
        editor.set_ui_preview(Some(PreviewSettings::default()))?;
        let context = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::pos2(20.0, 25.0), egui::vec2(480.0, 300.0));
        let frame = |editor: &mut Editor, events| {
            let _output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect.expand(15.0)),
                    events,
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        let response = ui.interact(
                            rect,
                            egui::Id::new("canvas drag test"),
                            egui::Sense::click_and_drag(),
                        );
                        editor.interact_ui_canvas(ui, &response, rect).unwrap();
                    });
                },
            );
        };
        let point = |editor: &mut Editor, id| {
            let (document_id, document) =
                document_for_scene(&editor.session, &editor.selected).unwrap();
            let inspection = editor
                .ui_authoring
                .preview(document_id, document, document.startup_layer)
                .unwrap();
            let item = inspection.items.iter().find(|item| item.id == id).unwrap();
            let [w, h] = inspection.settings.dimensions();
            rect.min
                + egui::vec2(
                    (item.bounds.min[0] + item.bounds.max[0]) * 0.5 / w,
                    (item.bounds.min[1] + item.bounds.max[1]) * 0.5 / h,
                ) * rect.size()
        };
        let offset = |editor: &Editor, id: WidgetId| {
            let (_, document) = document_for_scene(&editor.session, &editor.selected).unwrap();
            document
                .nodes
                .iter()
                .find(|node| node.id == id)
                .unwrap()
                .layout
                .offset
        };

        frame(&mut editor, vec![]);
        let from = point(&mut editor, 5);
        let to = from + egui::vec2(-20.0, 18.0);
        let revision = editor.session.revision();
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        frame(&mut editor, vec![egui::Event::PointerMoved(to)]);
        assert!(editor.ui_authoring.canvas_drag.is_some());
        assert_eq!(editor.session.revision(), revision);
        frame(&mut editor, vec![escape()]);
        frame(&mut editor, vec![button(to, false)]);
        assert_eq!(offset(&editor, 5), [0.0; 2]);
        assert_eq!(editor.session.revision(), revision);

        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        frame(&mut editor, vec![egui::Event::PointerMoved(to)]);
        frame(&mut editor, vec![button(to, false)]);
        assert_eq!(offset(&editor, 5), [-40.0, 36.0]);
        assert_eq!(point(&mut editor, 5), to);
        assert_eq!(editor.session.revision(), revision + 1);
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(offset(&editor, 5), [0.0; 2]);
        editor.apply_edit(EditCommand::Redo {})?;
        assert_eq!(offset(&editor, 5), [-40.0, 36.0]);

        let child = point(&mut editor, 3);
        let end = child + egui::vec2(36.0, 30.0);
        let revision = editor.session.revision();
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(child), button(child, true)],
        );
        frame(&mut editor, vec![egui::Event::PointerMoved(end)]);
        frame(&mut editor, vec![button(end, false)]);
        assert_eq!(offset(&editor, 3), [0.0; 2]);
        assert_eq!(editor.session.revision(), revision);
        assert_eq!(
            editor
                .selected_ui_widget()
                .map(|selection| selection.widget),
            Some(3)
        );

        assert!(!editor.ui_resize_hit(rect, child)?);
        let id = document_for_scene(&editor.session, &editor.selected)
            .unwrap()
            .0
            .clone();
        editor.select_ui_widget(Some(WidgetSelection {
            document: id,
            widget: 5,
        }))?;
        let bounds = |editor: &mut Editor| {
            let (id, document) = document_for_scene(&editor.session, &editor.selected).unwrap();
            let inspection = editor
                .ui_authoring
                .preview(id, document, document.startup_layer)
                .unwrap();
            let item = inspection.items.iter().find(|item| item.id == 5).unwrap();
            canvas_rect(rect, inspection.settings.dimensions(), item.bounds)
        };
        let original = bounds(&mut editor);
        let from = original.left_bottom();
        let to = from + egui::vec2(-16.0, 10.0);
        assert!(editor.ui_resize_hit(rect, from)?);
        frame(
            &mut editor,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        frame(&mut editor, vec![egui::Event::PointerMoved(to)]);
        let drag = editor.ui_authoring.canvas_drag.as_ref().unwrap();
        let (proposed, guide) = drag.at(to);
        assert_eq!(proposed.size, Some([122.0, 54.0]));
        assert_eq!(proposed.offset, [-40.0, 36.0]);
        assert_eq!(guide.right_top(), original.right_top());
        assert_eq!(guide.left_bottom(), to);
        assert_eq!(editor.session.revision(), revision);
        frame(&mut editor, vec![button(to, false)]);
        assert_eq!(bounds(&mut editor), guide);
        assert_eq!(editor.session.revision(), revision + 1);
        editor.apply_edit(EditCommand::Undo {})?;
        assert_eq!(bounds(&mut editor), original);
        editor.apply_edit(EditCommand::Redo {})?;
        assert_eq!(bounds(&mut editor), guide);
        Ok(())
    }
}
