use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_ui::{PreviewScrollDrag, menu::Menu};

use super::{attached_document, canvas::canvas_point, scene_startup_page};
use crate::editor::Editor;

const PRIMARY: egui::PointerButton = egui::PointerButton::Primary;
const POINTS_PER_SCROLL_ROW: f32 = 40.0;

pub(super) struct ScrollDrag {
    canvas: egui::Rect,
    drag: PreviewScrollDrag,
}

impl Editor {
    pub(in crate::editor) fn scroll_ui_preview(
        &mut self,
        position: [f32; 2],
        rows: f32,
    ) -> Result<bool> {
        self.ensure_editing()?;
        let [width, height] = self
            .runtime_ui_preview()
            .context("Open UI Design to scroll its preview")?
            .dimensions();
        ensure!(rows.is_finite(), "Invalid scroll amount");
        ensure!(
            (0.0..width).contains(&position[0]) && (0.0..height).contains(&position[1]),
            "Scroll position is outside the preview"
        );
        self.change_design_scroll(|menu| menu.scroll_preview(position, rows))
    }

    fn change_design_scroll<T>(&mut self, action: impl FnOnce(&mut Menu) -> T) -> Result<T> {
        let (scene, id, document) = attached_document(&self.session, &self.selected)
            .context("This scene has no runtime UI")?;
        let authoring = &mut self.ui_authoring;
        authoring.ensure_design_preview(id, document, scene_startup_page(scene, document))?;
        let design = authoring
            .inspection
            .as_mut()
            .context("UI Design preview unavailable")?;
        let prior = design.menu.preview_scroll_state();
        let result = action(&mut design.menu);
        let offset = design.menu.preview_scroll_state();
        if offset != prior {
            design.refresh();
            let layer = design.inspection.settings.layer;
            authoring.save_scroll_offset(id, layer, offset);
            self.preview_pending = true;
        }
        Ok(result)
    }

    pub(super) fn interact_ui_design_scroll(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        canvas: egui::Rect,
    ) -> Result<bool> {
        let (pressed, held) = ui.input(|input| {
            (
                input.pointer.button_pressed(PRIMARY),
                input.pointer.button_down(PRIMARY) && !input.pointer.button_released(PRIMARY),
            )
        });
        if std::mem::take(&mut self.ui_authoring.scroll_release_pending) && !pressed {
            self.ui_authoring.scroll_release_pending = held;
            return Ok(true);
        }
        let continuing = self.ui_authoring.scroll_drag.take();
        let suspended = ui.input(|input| !input.focused || input.key_pressed(egui::Key::Escape));
        if suspended || !response.enabled() || ui.ctx().any_popup_open() {
            self.ui_authoring.scroll_release_pending = continuing.is_some() && held;
            return Ok(continuing.is_some());
        }
        let Some(settings) = self.runtime_ui_preview() else {
            self.ui_authoring.scroll_release_pending = continuing.is_some() && held;
            return Ok(continuing.is_some());
        };
        let to_pixels = |point| canvas_point(canvas, point, settings.dimensions());
        let area = canvas.intersect(response.interact_rect);
        let mut start = 0;
        let captured = if let Some(capture) = continuing {
            if capture.canvas != canvas {
                self.ui_authoring.scroll_release_pending = held;
                return Ok(true);
            }
            Some(capture)
        } else {
            let press = ui.input(|input| {
                input
                    .events
                    .iter()
                    .enumerate()
                    .find_map(|(i, event)| match *event {
                        egui::Event::PointerButton {
                            pos,
                            button: PRIMARY,
                            pressed: true,
                            ..
                        } if area.contains(pos) => Some((i + 1, pos)),
                        _ => None,
                    })
            });
            if let Some((after_press, origin)) = press
                && ui.ctx().layer_id_at(origin) == Some(response.layer_id)
                && !self.ui_resize_hit(canvas, origin)?
            {
                start = after_press;
                self.change_design_scroll(|menu| {
                    menu.begin_preview_scrollbar_drag(to_pixels(origin))
                })?
                .map(|drag| ScrollDrag { canvas, drag })
            } else {
                None
            }
        };
        if let Some(mut capture) = captured {
            let (endpoint, held) = ui.input(|input| {
                let released = input.events[start..].iter().find_map(|event| match *event {
                    egui::Event::PointerButton {
                        pos,
                        button: PRIMARY,
                        pressed: false,
                        ..
                    } => Some(pos),
                    _ => None,
                });
                let held = released.is_none() && input.pointer.button_down(PRIMARY);
                (
                    released.or_else(|| held.then(|| input.pointer.interact_pos()).flatten()),
                    held,
                )
            });
            if let Some(endpoint) = endpoint {
                self.change_design_scroll(|menu| {
                    menu.drag_preview_scrollbar(&mut capture.drag, to_pixels(endpoint))
                })?;
            }
            self.ui_authoring.scroll_drag = held.then_some(capture);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            return Ok(true);
        }
        let Some(point) = response.hover_pos().filter(|point| area.contains(*point)) else {
            return Ok(false);
        };
        let (delta, competing_input) = ui.input(|input| {
            (
                input.smooth_scroll_delta.y,
                input.pointer.any_down()
                    || input.pointer.any_released()
                    || input.modifiers.ctrl
                    || input.modifiers.command,
            )
        });
        if delta != 0.0
            && !competing_input
            && self.scroll_ui_preview(to_pixels(point), -delta / POINTS_PER_SCROLL_ROW)?
        {
            ui.input_mut(|input| input.smooth_scroll_delta.y = 0.0);
            return Ok(true);
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::Value;
    use zeph_asset::AssetId;
    use zeph_render::editing::EditSession;
    use zeph_ui::{Direction, Layer, menu::Command as MenuCommand};

    use super::*;
    use crate::{editor::play::Command, preview::PreviewSettings};

    fn panel(editor: &mut Editor) -> Result<Value> {
        Ok(editor.inspect_ui_authoring()?["preview"]["scroll_panels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == 28)
            .unwrap()
            .clone())
    }

    #[test]
    fn ui_design_scroll_reveals_widgets_and_stays_out_of_test_ui_and_history() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut editor = Editor::from_session(EditSession::load(&path)?, &path, None);
        editor.select("runtime-ui-scroll".into());
        let settings = PreviewSettings {
            layer: Layer::Settings,
            ..PreviewSettings::default()
        };
        editor.set_ui_preview(Some(settings))?;
        let before = editor.session.manifest_json()?;
        let revision = editor.session.revision();
        let initial = panel(&mut editor)?;
        assert_eq!(initial["offset"], 0.0);
        let position = |rect: &Value| {
            [0, 1].map(|axis| {
                ((rect["min"][axis].as_f64().unwrap() + rect["max"][axis].as_f64().unwrap()) * 0.5)
                    as f32
            })
        };
        let view = position(&initial["viewport"]);
        assert!(editor.scroll_ui_preview(view, 100.0)?);
        let scrolled = panel(&mut editor)?;
        assert_eq!(scrolled["offset"], scrolled["maximum"]);
        assert!(scrolled["offset"].as_f64().unwrap() > 0.0);
        assert!(editor.scroll_ui_preview(view, 1.0)?);
        assert_eq!(panel(&mut editor)?, scrolled);
        let inspection = editor.inspect_ui_authoring()?;
        let item = inspection["preview"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == 27)
            .unwrap();
        assert_eq!(editor.pick_ui_widget(position(&item["bounds"]))?["hit"], 27);

        editor.set_ui_preview(Some(PreviewSettings {
            layer: Layer::Hud,
            ..settings
        }))?;
        assert!(
            editor.inspect_ui_authoring()?["preview"]["scroll_panels"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        editor.set_ui_preview(Some(settings))?;
        assert_eq!(panel(&mut editor)?, scrolled);

        editor.change_play(Command::StartUiTest)?;
        editor.runtime_ui_command(MenuCommand::Pause)?;
        editor.runtime_ui_command(MenuCommand::Navigate {
            direction: Direction::Down,
        })?;
        editor.runtime_ui_command(MenuCommand::Activate)?;
        let menu = editor
            .play
            .session
            .as_ref()
            .unwrap()
            .renderer
            .menu()
            .unwrap();
        assert_eq!(menu.ui().layer(), Layer::Settings);
        assert_eq!(menu.ui().scroll_panel(28).unwrap().offset, 0.0);
        editor.change_play(Command::Stop)?;
        assert_eq!(panel(&mut editor)?, scrolled);
        assert_eq!(editor.session.revision(), revision);
        assert_eq!(editor.session.manifest_json()?, before);
        Ok(())
    }

    #[test]
    fn ui_design_scroll_gives_an_overlapping_resize_handle_priority() -> Result<()> {
        let manifest = br#"{
            "version": 1, "title": "Scroll Resize", "default_scene": "main",
            "scenes": [{"id":"main", "title":"Main", "background":[0,0,0],
                "geometry":{"type":"entities","entities":[]},
                "runtime_ui":{"document":"ui/main","font":"texture/canvas-font"}}],
            "runtime_ui_overrides":{"ui/main":{"schema_version":3,"nodes":[
                {"id":1,"layout":{"flow":"column","scroll_y":true,"size":[160,100]}},
                {"id":2,"parent":1,"kind":{"type":"label"},"layout":{"size":[140,80]}},
                {"id":3,"parent":1,"kind":{"type":"label"},"layout":{"size":[140,80]}}
            ]}}
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(manifest.as_slice())?,
            Path::new("."),
            None,
        );
        let settings = PreviewSettings::default();
        editor.set_ui_preview(Some(settings))?;
        editor.select_ui_widget(Some(super::super::WidgetSelection {
            document: AssetId::parse("ui/main")?,
            widget: 1,
        }))?;
        let canvas =
            egui::Rect::from_min_size(egui::pos2(16.0, 16.0), settings.dimensions().into());
        let corner = canvas.min + egui::vec2(158.0, 98.0);
        assert!(editor.ui_resize_hit(canvas, corner)?);
        let context = egui::Context::default();
        let frame = |editor: &mut Editor, events| {
            let mut consumed = false;
            let _ = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(canvas.expand(12.0)),
                    events,
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        let response = ui.interact(
                            canvas,
                            egui::Id::new("scroll canvas"),
                            egui::Sense::click_and_drag(),
                        );
                        consumed = editor
                            .interact_ui_design_scroll(ui, &response, canvas)
                            .unwrap();
                    });
                },
            );
            consumed
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: PRIMARY,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut editor, Vec::new());
        assert!(!frame(
            &mut editor,
            vec![egui::Event::PointerMoved(corner), button(corner, true)]
        ));
        assert!(editor.ui_authoring.scroll_drag.is_none());
        frame(&mut editor, vec![button(corner, false)]);
        let track = canvas.min + egui::vec2(158.0, 70.0);
        assert!(frame(
            &mut editor,
            vec![egui::Event::PointerMoved(track), button(track, true)]
        ));
        assert!(editor.ui_authoring.scroll_drag.is_some());
        editor.ui_authoring.invalidate();
        assert!(editor.ui_authoring.scroll_drag.is_none());
        assert!(frame(&mut editor, vec![button(track, false)]));
        assert!(!editor.ui_authoring.scroll_release_pending);
        Ok(())
    }
}
