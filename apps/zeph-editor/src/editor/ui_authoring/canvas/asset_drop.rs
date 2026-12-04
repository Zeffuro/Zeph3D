use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::editing::RuntimeUiEdit;
use zeph_ui::{Image, ImageFit, Layer, Layout, Node, Rect, Widget};

use super::{BUTTON, canvas_point, canvas_rect};
use crate::editor::{
    Editor,
    assets::{
        DraggedAsset, ImportDestination, ImportPlacement, file_drop_target, is_texture_source,
    },
    ui_authoring::{attached_document, next_widget_id, scene_startup_page},
};

#[cfg(test)]
mod tests;

struct ImageSlot {
    document: AssetId,
    layer: Layer,
    layout: Layout,
    bounds: egui::Rect,
    has_space: bool,
}

impl Editor {
    pub(super) fn interact_canvas_texture_drop(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        canvas: egui::Rect,
    ) -> Result<bool> {
        let Some(texture) = self.assets.hovered_texture_on(response) else {
            return Ok(false);
        };
        let (released, pointer) = ui.input(|input| {
            let released = input.pointer.button_released(BUTTON);
            let pointer = if released {
                input.pointer.interact_pos()
            } else {
                input.pointer.hover_pos()
            };
            (released, pointer)
        });
        let visible = canvas.intersect(ui.clip_rect());
        let Some(pointer) = pointer.filter(|&point| visible.contains(point)) else {
            return Ok(false);
        };
        let Some(slot) = self.canvas_image_slot(canvas, pointer)? else {
            return Ok(true);
        };
        if released {
            if response.dnd_release_payload::<DraggedAsset>().is_none() {
                return Ok(true);
            }
            if self.finish_ui_widget_input(ui.ctx()) {
                self.add_canvas_image(slot.document, slot.layer, slot.layout, texture.id.clone())?;
                Self::request_ui_inspector(ui.ctx());
            }
        } else {
            self.paint_canvas_image_guide(ui, visible, &slot);
        }
        Ok(true)
    }

    pub(super) fn interact_canvas_image_file_drop(
        &mut self,
        ui: &egui::Ui,
        canvas: egui::Rect,
    ) -> Result<bool> {
        let Some(target) = file_drop_target(ui, canvas) else {
            return Ok(false);
        };
        let slot = self.canvas_image_slot(canvas, target.point)?;
        let waiting_on_job = self.assets.is_busy() && target.wayland_generation.is_none();
        let ready = self.document.is_some()
            && !self.session.has_active_transaction()
            && self.ui_authoring.canvas_drag.is_none();
        let guidance = "Drop one PNG, JPEG, or KTX2 texture";
        if !target.released {
            let texture = ui.input(|input| match input.raw.hovered_files.as_slice() {
                [file] => file.path.as_deref().is_none_or(is_texture_source),
                _ => false,
            });
            let label = if waiting_on_job {
                "Wait for the current asset job"
            } else if !ready {
                "Finish the current edit to place an image"
            } else if !texture {
                guidance
            } else if let Some(slot) = &slot {
                if slot.has_space {
                    self.paint_canvas_image_guide(ui, canvas.intersect(ui.clip_rect()), slot);
                    if self.assets.is_busy() {
                        "Release to queue image placement"
                    } else {
                        "Release to import and place image"
                    }
                } else {
                    "Runtime UI widget limit reached"
                }
            } else {
                "Drop inside the UI safe area"
            };
            Self::draw_placement_import_status(ui, canvas.intersect(ui.clip_rect()), label);
            return Ok(true);
        }
        let [path] = <[_; 1]>::try_from(target.take_paths(ui.ctx()))
            .map_err(|_| anyhow::anyhow!("{guidance}"))?;
        ensure!(is_texture_source(&path), "{guidance}");
        ensure!(
            !waiting_on_job,
            "Wait for the current asset job before dropping an image"
        );
        let slot = slot.context("Drop inside the UI safe area")?;
        ensure!(slot.has_space, "Runtime UI widget limit reached");
        ensure!(ready, "Finish the current edit to place an image");
        if !self.finish_ui_widget_input(ui.ctx()) {
            return Ok(true);
        }
        let project = self
            .document
            .as_ref()
            .context("Open a project to import an image")?
            .path()
            .to_owned();
        self.assets.submit_placement_file_drop(
            path,
            ImportPlacement {
                document: project,
                scene: self.selected.clone(),
                revision: self.session.revision(),
                wayland_generation: target.wayland_generation,
                destination: ImportDestination::UiImage {
                    document: slot.document,
                    layer: slot.layer,
                    layout: slot.layout,
                },
            },
        )?;
        self.error = None;
        self.status = "Importing image for UI placement".into();
        ui.ctx().request_repaint();
        Ok(true)
    }

    fn canvas_image_slot(
        &mut self,
        canvas: egui::Rect,
        pointer: egui::Pos2,
    ) -> Result<Option<ImageSlot>> {
        if self.runtime_ui_preview().is_none() {
            return Ok(None);
        }
        let Some((scene, id, document)) = attached_document(&self.session, &self.selected) else {
            return Ok(None);
        };
        let preview =
            self.ui_authoring
                .preview(id, document, scene_startup_page(scene, document))?;
        let dimensions = preview.settings.dimensions();
        let position = canvas_point(canvas, pointer, dimensions);
        Ok(
            image_placement(position, preview.safe_area, preview.scale).map(|(layout, bounds)| {
                ImageSlot {
                    document: id.clone(),
                    layer: preview.settings.layer,
                    layout,
                    bounds: canvas_rect(canvas, dimensions, bounds),
                    has_space: document.nodes.len() < zeph_ui::MAX_NODES,
                }
            }),
        )
    }

    fn paint_canvas_image_guide(&self, ui: &egui::Ui, clip: egui::Rect, slot: &ImageSlot) {
        if slot.has_space && !self.extensions.current().hide_asset_drop_preview {
            let painter = ui.painter().with_clip_rect(clip);
            let color = crate::editor::theme::accent(ui);
            painter.rect_filled(slot.bounds, 0.0, color.gamma_multiply(0.13));
            painter.rect_stroke(slot.bounds, 0.0, (2.0, color), egui::StrokeKind::Inside);
        }
    }

    pub(in crate::editor) fn can_finish_canvas_image_drop(
        &self,
        document: &AssetId,
        layer: Layer,
    ) -> bool {
        !self.session.has_active_transaction()
            && self.ui_authoring.canvas_drag.is_none()
            && self
                .ui_authoring
                .draft
                .as_ref()
                .is_none_or(|draft| !draft.dirty() && draft.active_input.is_none())
            && !self.ui_authoring.script_name.has_uncommitted_text()
            && self
                .runtime_ui_preview()
                .is_some_and(|preview| preview.layer == layer)
            && attached_document(&self.session, &self.selected)
                .is_some_and(|(_, id, ui)| id == document && ui.has_layer(layer))
    }

    pub(in crate::editor) fn add_canvas_image(
        &mut self,
        document: AssetId,
        layer: Layer,
        layout: Layout,
        texture: AssetId,
    ) -> Result<()> {
        let (_, current, authored) = attached_document(&self.session, &self.selected)
            .context("This scene has no Runtime UI")?;
        ensure!(
            current == &document && authored.has_layer(layer),
            "The active UI page changed"
        );
        let widget = next_widget_id(authored).context("Runtime UI widget limit reached")?;
        let node = Node {
            id: widget,
            layer: Some(layer),
            kind: Widget::Image,
            image: Some(Box::new(Image {
                texture,
                fit: ImageFit::Contain,
                alpha: Default::default(),
            })),
            layout,
            ..Node::default()
        };
        self.apply_ui_panel_edit(document, RuntimeUiEdit::AddWidget { node })
    }
}

fn image_placement(point: [f32; 2], safe: Rect, scale: f32) -> Option<(Layout, Rect)> {
    if !safe.contains(point) || safe.is_empty() {
        return None;
    }
    let available = safe.size();
    let size = [128.0_f32, 96.0].map(|units| units * scale);
    let size: [f32; 2] = std::array::from_fn(|axis| size[axis].min(available[axis]));
    let min: [f32; 2] = std::array::from_fn(|axis| {
        let end = (safe.max[axis] - size[axis]).max(safe.min[axis]);
        (point[axis] - size[axis] * 0.5).clamp(safe.min[axis], end)
    });
    let layout = Layout {
        offset: std::array::from_fn(|axis| {
            ((min[axis] - safe.min[axis]) / scale).min(Layout::MAX_OFFSET)
        }),
        size: Some(size.map(|extent| extent / scale)),
        ..Layout::default()
    };
    let min = std::array::from_fn(|axis| safe.min[axis] + layout.offset[axis] * scale);
    let bounds = Rect {
        min,
        max: std::array::from_fn(|axis| min[axis] + size[axis]),
    };
    Some((layout, bounds))
}
