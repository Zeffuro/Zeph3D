use eframe::egui;

use crate::editor::Editor;

const STEP: f32 = 1.25;
const MAX_ZOOM: f32 = 16.0;
const PAN: egui::PointerButton = egui::PointerButton::Middle;

pub(super) struct CanvasView {
    zoom: f32,
    pan: egui::Vec2,
    pan_pointer: Option<egui::Pos2>,
    pointer_chord: bool,
}

impl Default for CanvasView {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            pan_pointer: None,
            pointer_chord: false,
        }
    }
}

impl CanvasView {
    fn rect(&mut self, workspace: egui::Rect, pixels: egui::Vec2) -> egui::Rect {
        let fit = (workspace.width() / pixels.x).min(workspace.height() / pixels.y);
        let size = pixels * (fit * self.zoom);
        let travel = ((size - workspace.size()) * 0.5).max(egui::Vec2::ZERO);
        self.pan = self.pan.clamp(-travel, travel);
        egui::Rect::from_center_size(workspace.center() + self.pan, size)
    }

    fn zoom_at(&mut self, multiplier: f32, offset: egui::Vec2) {
        let next = (self.zoom * multiplier).clamp(1.0, MAX_ZOOM);
        self.pan = offset + (self.pan - offset) * (next / self.zoom);
        self.zoom = next;
    }

    fn accepts_pointer(&mut self, ui: &egui::Ui) -> bool {
        use egui::PointerButton::{Extra1, Extra2, Middle, Primary, Secondary};
        let (involved, held) = ui.input(|input| {
            let pointer = &input.pointer;
            let involved = [Primary, Middle, Secondary, Extra1, Extra2]
                .into_iter()
                .filter(|button| {
                    pointer.button_down(*button)
                        || pointer.button_pressed(*button)
                        || pointer.button_released(*button)
                })
                .count();
            (involved, pointer.any_down())
        });
        let blocked = self.pointer_chord || involved > 1;
        self.pointer_chord = blocked && held;
        if blocked {
            self.pan_pointer = None;
        }
        !blocked
    }

    fn navigate(&mut self, ui: &egui::Ui, response: &egui::Response) {
        let editing = ui.input(|input| {
            input.pointer.primary_down()
                || input.pointer.button_released(egui::PointerButton::Primary)
                || !input.focused
                || input.key_pressed(egui::Key::Escape)
        });
        if editing || !response.enabled() || ui.ctx().any_popup_open() {
            self.pan_pointer = None;
            return;
        }
        if self.pan_with_middle_button(ui, response) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if let Some(position) = response.hover_pos() {
            let multiplier = ui.input_mut(|input| {
                let scroll = std::mem::take(&mut input.smooth_scroll_delta.y);
                input.zoom_delta() * STEP.powf((scroll / 48.0).clamp(-4.0, 4.0))
            });
            if multiplier != 1.0 {
                self.zoom_at(multiplier, position - response.rect.center());
            }
        }
    }

    fn pan_with_middle_button(&mut self, ui: &egui::Ui, response: &egui::Response) -> bool {
        let start = self.pan_pointer.take().map(|point| (point, 0)).or_else(|| {
            let press = ui.input(|input| {
                input
                    .events
                    .iter()
                    .enumerate()
                    .find_map(|(index, event)| match *event {
                        egui::Event::PointerButton {
                            pos,
                            button: PAN,
                            pressed: true,
                            ..
                        } if response.interact_rect.contains(pos) => Some((pos, index + 1)),
                        _ => None,
                    })
            })?;
            (ui.ctx().layer_id_at(press.0) == Some(response.layer_id)).then_some(press)
        });
        let Some((previous, first_motion)) = start else {
            return false;
        };
        let (position, held) = ui.input(|input| {
            let release = input.events[first_motion..]
                .iter()
                .find_map(|event| match *event {
                    egui::Event::PointerButton {
                        pos,
                        button: PAN,
                        pressed: false,
                        ..
                    } => Some(pos),
                    _ => None,
                });
            let held = release.is_none() && input.pointer.button_down(PAN);
            let point = release.or_else(|| held.then(|| input.pointer.interact_pos()).flatten());
            (point.unwrap_or(previous), held)
        });
        self.pan += position - previous;
        self.pan_pointer = held.then_some(position);
        true
    }

    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.zoom > 1.0, egui::Button::new("−"))
                .on_hover_text("Zoom out")
                .clicked()
            {
                self.zoom_at(STEP.recip(), egui::Vec2::ZERO);
            }
            if ui
                .button("Fit")
                .on_hover_text("Fit the whole canvas. Ctrl+wheel zooms and middle-drag pans.")
                .clicked()
            {
                *self = Self::default();
            }
            if ui
                .add_enabled(self.zoom < MAX_ZOOM, egui::Button::new("+"))
                .on_hover_text("Zoom in")
                .clicked()
            {
                self.zoom_at(STEP, egui::Vec2::ZERO);
            }
        });
    }
}

impl Editor {
    pub(in crate::editor) fn render_ui_design_canvas(&mut self, ui: &mut egui::Ui) {
        let Some(texture) = self
            .preview
            .as_ref()
            .filter(|_| self.preview_ready)
            .map(|preview| preview.texture_id())
        else {
            self.ui_authoring.canvas_view.pan_pointer = None;
            self.ui_authoring.abort_scroll_drag();
            self.cancel_ui_canvas_drag();
            ui.centered_and_justified(|ui| ui.weak("UI preview unavailable"));
            return;
        };
        let extent = self.preview_extent();
        let pixels = egui::vec2(extent.width as f32, extent.height as f32);
        let (workspace, response) =
            ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        if !workspace.is_positive() {
            self.ui_authoring.canvas_view.pan_pointer = None;
            self.ui_authoring.abort_scroll_drag();
            self.cancel_ui_canvas_drag();
            return;
        }
        let accepts_pointer = self.ui_authoring.canvas_view.accepts_pointer(ui);
        let mut canvas = self.ui_authoring.canvas_view.rect(workspace, pixels);
        let mut consumed = false;
        if accepts_pointer && self.ui_authoring.canvas_drag.is_none() {
            if !self.preview_pending
                || self.ui_authoring.scroll_drag.is_some()
                || self.ui_authoring.scroll_release_pending
            {
                match self.interact_ui_design_scroll(ui, &response, canvas) {
                    Ok(handled) => consumed = handled,
                    Err(error) => {
                        self.ui_authoring.abort_scroll_drag();
                        self.error = Some(format!("UI Canvas: {error:#}"));
                        consumed = true;
                    }
                }
            }
            if !consumed {
                let view = &mut self.ui_authoring.canvas_view;
                view.navigate(ui, &response);
                canvas = view.rect(workspace, pixels);
            }
        } else {
            self.ui_authoring.abort_scroll_drag();
        }
        ui.scope(|ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(workspace));
            egui::Image::new((texture, canvas.size())).paint_at(ui, canvas);
            if self.assets.placing_image_import() {
                Self::draw_placement_import_status(
                    ui,
                    canvas.intersect(ui.clip_rect()),
                    "Importing image…",
                );
            }
            if self.preview_pending {
                self.cancel_ui_canvas_drag();
                return;
            }
            self.draw_ui_guides(ui, canvas);
            if !accepts_pointer {
                self.cancel_ui_canvas_drag();
                return;
            }
            if consumed {
                return;
            }
            if let Err(error) = self.interact_ui_canvas(ui, &response, canvas) {
                self.cancel_ui_canvas_drag();
                self.error = Some(format!("UI Canvas: {error:#}"));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_view_zooms_under_pointer_and_clamps_pan_to_the_image() {
        let workspace = egui::Rect::from_min_size(egui::pos2(20.0, 30.0), egui::vec2(800.0, 600.0));
        let pixels = egui::vec2(3840.0, 2160.0);
        let mut view = CanvasView::default();
        let fit = view.rect(workspace, pixels);
        assert_eq!(fit.size(), egui::vec2(800.0, 450.0));
        assert_eq!(fit.center(), workspace.center());
        let pointer = workspace.center() + egui::vec2(40.0, -20.0);
        view.zoom_at(2.0, pointer - workspace.center());
        let zoomed = view.rect(workspace, pixels);
        assert_eq!(zoomed.size(), fit.size() * 2.0);
        assert_eq!(pointer - zoomed.min, (pointer - fit.min) * 2.0);

        view.pan += egui::vec2(9999.0, -9999.0);
        let panned = view.rect(workspace, pixels);
        assert_eq!(panned.left(), workspace.left());
        assert_eq!(panned.bottom(), workspace.bottom());
        assert!(panned.contains_rect(workspace));

        view.zoom_at(0.001, pointer - workspace.center());
        assert_eq!(view.rect(workspace, pixels), fit);
        assert_eq!(view.pan, egui::Vec2::ZERO);
    }

    #[test]
    fn canvas_pan_keeps_the_release_endpoint_and_rejects_button_chords() {
        let context = egui::Context::default();
        let mut view = CanvasView::default();
        let mut frame = |events| {
            let _ = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500.0, 500.0),
                    )),
                    events,
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        let (_, response) = ui.allocate_exact_size(
                            ui.available_size(),
                            egui::Sense::click_and_drag(),
                        );
                        if view.accepts_pointer(ui) {
                            view.navigate(ui, &response);
                        }
                    });
                },
            );
            (view.pan, view.pan_pointer)
        };
        let start = egui::pos2(200.0, 100.0);
        let end = start + egui::vec2(32.0, 24.0);
        let press = |button, pressed, pos| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![]);
        let result = frame(vec![
            press(PAN, true, start),
            egui::Event::PointerMoved(end),
            press(PAN, false, end),
            egui::Event::PointerMoved(end + egui::vec2(80.0, 20.0)),
        ]);
        assert_eq!(result, (end - start, None));
        frame(vec![press(PAN, true, start)]);
        frame(vec![press(egui::PointerButton::Primary, true, start)]);
        frame(vec![
            egui::Event::PointerMoved(end),
            press(egui::PointerButton::Primary, false, end),
        ]);
        assert_eq!(frame(vec![press(PAN, false, end)]), result);
    }
}
