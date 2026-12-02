use anyhow::Result;
use eframe::egui;

use super::{Editor, ViewCommand};

impl Editor {
    pub(in crate::editor) fn game_view_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> Result<()> {
        let mut mapped_scroll = None;
        if let Some(session) = self.play.session.as_mut() {
            let dimensions = session.dimensions();
            let cursor = (session.renderer.uses_visual_pointer()
                && session.position_dialog.is_none()
                && response.hovered()
                && ui.input(|i| i.focused)
                && !ui.ctx().any_popup_open())
            .then(|| response.hover_pos())
            .flatten()
            .map(|pos| {
                let point = (pos - response.rect.min) / response.rect.size();
                [
                    f64::from(point.x * dimensions[0]),
                    f64::from(point.y * dimensions[1]),
                ]
            });
            if session.position_dialog.is_some() {
                self.preview_pending |= session
                    .renderer
                    .update_visual_pointer(session.extent(), None);
                ui.ctx()
                    .memory_mut(|memory| memory.surrender_focus(response.id));
                return Ok(());
            }
            if let Some(input) = &mut session.input {
                let menu_had_input = session
                    .renderer
                    .menu()
                    .is_some_and(zeph_ui::menu::Menu::captures_gameplay);
                let navigation = session.renderer.has_navigation();
                if std::mem::take(&mut session.focus_test_view)
                    || (navigation
                        && !menu_had_input
                        && response.clicked_by(egui::PointerButton::Secondary))
                {
                    response.request_focus();
                }
                let mouse_used = match input.sample(response, &mut session.renderer, dimensions) {
                    Ok((changed, mouse_used)) => {
                        self.preview_pending |= changed;
                        mouse_used
                    }
                    Err(error) => {
                        self.error = Some(format!("Game view: {error:#}"));
                        Default::default()
                    }
                };
                self.preview_pending |= session
                    .renderer
                    .update_visual_pointer(session.extent(), cursor);
                session.collect_menu_input();
                if navigation
                    && response.hovered()
                    && !menu_had_input
                    && !session
                        .renderer
                        .menu()
                        .is_some_and(zeph_ui::menu::Menu::captures_gameplay)
                    && let Some(point) = response.interact_pointer_pos()
                {
                    use zeph_render::NavigationPointer;
                    let modifiers = ui.input(|input| input.modifiers);
                    let intent = if response.clicked_by(egui::PointerButton::Primary)
                        && !mouse_used.button(egui::PointerButton::Primary)
                    {
                        Some(NavigationPointer::Select {
                            additive: modifiers.shift,
                        })
                    } else if response.clicked_by(egui::PointerButton::Secondary)
                        && !mouse_used.button(egui::PointerButton::Secondary)
                    {
                        if modifiers.ctrl && session.renderer.has_baked_navigation() {
                            Some(NavigationPointer::ToggleBlocker)
                        } else {
                            Some(NavigationPointer::Move {
                                queued: modifiers.shift,
                            })
                        }
                    } else {
                        None
                    };
                    if let Some(intent) = intent {
                        let relative = (point - response.rect.min) / response.rect.size();
                        let position = [
                            f64::from(relative.x * dimensions[0]),
                            f64::from(relative.y * dimensions[1]),
                        ];
                        session.navigation_pointer(position, intent)?;
                        self.preview_pending = true;
                    }
                    return Ok(());
                }
                if session.renderer.has_character()
                    && response.hovered()
                    && !session
                        .renderer
                        .menu()
                        .is_some_and(zeph_ui::menu::Menu::captures_gameplay)
                {
                    if response.dragged_by(egui::PointerButton::Secondary)
                        && !mouse_used.button(egui::PointerButton::Secondary)
                    {
                        let delta = response.drag_delta();
                        session.change_view(ViewCommand::Orbit {
                            yaw: -delta.x * 0.012,
                            pitch: -delta.y * 0.012,
                        })?;
                    }
                    let scroll = mouse_used
                        .camera_scroll
                        .unwrap_or_else(|| ui.input(|input| input.smooth_scroll_delta.y));
                    if scroll != 0.0 {
                        session.change_view(ViewCommand::Zoom {
                            distance_delta: -scroll * 0.006,
                        })?;
                    }
                }
                if !session.renderer.uses_wasm_action_input()
                    || self.session.project().scene_supports_replay(session.scene)
                {
                    return Ok(());
                }
                mapped_scroll = mouse_used.camera_scroll;
            } else {
                self.preview_pending |= session
                    .renderer
                    .update_visual_pointer(session.extent(), cursor);
            }
        }
        if response.clicked() {
            response.request_focus();
        }
        if !response.has_focus() || ui.ctx().text_edit_focused() || ui.ctx().any_popup_open() {
            return Ok(());
        }
        let runtime = self
            .play
            .session
            .as_ref()
            .and_then(|session| session.input.as_ref());
        let pass = ui.ctx().cumulative_pass_nr();
        let (rotation, zoom, projection) = ui.input(|input| {
            if !input.focused {
                return ([0.0, 0.0], 0.0, false);
            }
            let key_pressed = |key| {
                (input.key_pressed(key)
                    || runtime.is_some_and(|runtime| runtime.key_pressed_before_step(pass, key)))
                    && !runtime.is_some_and(|runtime| runtime.claims_key(key, input.modifiers))
            };
            let axis = |positive, negative| {
                i8::from(key_pressed(positive)) as f32 - i8::from(key_pressed(negative)) as f32
            };
            let rotation = [
                axis(egui::Key::ArrowRight, egui::Key::ArrowLeft) * 0.10,
                axis(egui::Key::ArrowUp, egui::Key::ArrowDown) * 0.10,
            ];
            let zoom = if response.hovered() {
                -mapped_scroll.unwrap_or(input.smooth_scroll_delta.y) * 0.006
            } else {
                0.0
            };
            (rotation, zoom, key_pressed(egui::Key::P))
        });
        if rotation != [0.0, 0.0] {
            self.change_game_view(ViewCommand::Orbit {
                yaw: rotation[0],
                pitch: rotation[1],
            })?;
        }
        if zoom != 0.0 {
            self.change_game_view(ViewCommand::Zoom {
                distance_delta: zoom,
            })?;
        }
        if projection {
            self.change_game_view(ViewCommand::ToggleProjection)?;
        }
        Ok(())
    }
}
