use anyhow::Result;
use eframe::egui::{self, PointerButton};

use super::{Editor, Session, ViewCommand};
use crate::editor::{
    input::pointer_left_window,
    navigation::cursor::{CursorGrab, pointer_motion},
    viewport::viewport_input_available,
};

const ORBIT_BUTTON: PointerButton = PointerButton::Secondary;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) enum ViewFocus {
    #[default]
    Preserve,
    Request,
    Release,
}

pub(super) struct CameraDrag {
    view: egui::Id,
    last: egui::Pos2,
    grab: Option<CursorGrab>,
}

impl CameraDrag {
    fn press(response: &egui::Response, start: usize) -> Option<(Self, usize)> {
        let ctx = &response.ctx;
        let (position, first_motion) =
            ctx.input(|input| {
                input.events.iter().enumerate().skip(start).find_map(
                    |(index, event)| match *event {
                        egui::Event::PointerButton {
                            pos,
                            button: ORBIT_BUTTON,
                            pressed: true,
                            ..
                        } if response.interact_rect.contains(pos) => Some((pos, index + 1)),
                        _ => None,
                    },
                )
            })?;
        (ctx.layer_id_at(position) == Some(response.layer_id)).then_some((
            Self {
                view: response.id,
                last: position,
                grab: None,
            },
            first_motion,
        ))
    }

    fn available(response: &egui::Response) -> bool {
        let ctx = &response.ctx;
        response.enabled()
            && !ctx.any_popup_open()
            && ctx.memory(|memory| memory.allows_interaction(response.layer_id))
            && ctx.input(|input| {
                viewport_input_available(input)
                    && !input.key_pressed(egui::Key::Escape)
                    && !input.events.iter().any(|event| {
                        matches!(event,
                            egui::Event::Key { key: egui::Key::F1, pressed: true, modifiers, .. }
                                if modifiers.matches_exact(egui::Modifiers::SHIFT)
                        )
                    })
            })
    }
}

impl Session {
    pub(in crate::editor) fn release_view_focus(&mut self) {
        self.camera_drag = None;
        self.view_focus = ViewFocus::Release;
    }

    fn sample_camera_drag(
        &mut self,
        response: &egui::Response,
        mut press: Option<(CameraDrag, usize)>,
    ) -> Result<bool> {
        let ctx = &response.ctx;
        let capture = self.renderer.camera_captures_pointer();
        let mut changed = false;
        while let Some((mut drag, first_motion)) = self
            .camera_drag
            .take()
            .map(|drag| (drag, 0))
            .or_else(|| {
                press
                    .take()
                    .map(|(drag, first_motion)| (Box::new(drag), first_motion))
            })
            .filter(|(drag, _)| drag.view == response.id && response.has_focus())
        {
            #[cfg(windows)]
            if let Some(grab) = &mut drag.grab {
                grab.observe();
            }
            let (delta, held, left) = ctx.input(|input| {
                let left = if capture {
                    None
                } else {
                    pointer_left_window(&input.events, first_motion)
                };
                let end = left.unwrap_or(input.events.len());
                let (delta, held) = pointer_motion(
                    &input.events[first_motion..end],
                    ORBIT_BUTTON,
                    left.is_some() || input.pointer.button_down(ORBIT_BUTTON),
                    drag.grab.is_some(),
                    &mut drag.last,
                );
                (delta, held && left.is_none(), left)
            });
            if delta != egui::Vec2::ZERO {
                self.change_view(ViewCommand::Orbit {
                    yaw: -delta.x * 0.012,
                    pitch: -delta.y * 0.012,
                })?;
                changed = true;
            }
            if held {
                if drag.grab.is_none() && capture {
                    drag.grab = Some(CursorGrab::start_camera(
                        ctx,
                        response.interact_rect,
                        &mut drag.last,
                    ));
                    ctx.request_repaint();
                }
                self.camera_drag = Some(drag);
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                break;
            }
            press = left.and_then(|index| CameraDrag::press(response, index + 1));
        }
        Ok(changed)
    }
}

impl Editor {
    pub(in crate::editor) fn game_camera_dragging(&self) -> bool {
        self.play
            .session
            .as_ref()
            .is_some_and(|session| session.camera_drag.is_some())
    }

    pub(in crate::editor) fn cancel_game_camera_drag(&mut self) {
        if let Some(session) = self.play.session.as_mut() {
            session.camera_drag = None;
        }
    }

    pub(in crate::editor) fn viewport_image_response(
        &mut self,
        ui: &egui::Ui,
        rect: egui::Rect,
    ) -> egui::Response {
        let id = ui.make_persistent_id("scene-image");
        // Clear inherited focus before egui can convert Space or Enter into a click.
        if let Some(session) = self.play.session.as_mut()
            && ui.input(viewport_input_available)
        {
            match std::mem::take(&mut session.view_focus) {
                ViewFocus::Release => ui.memory_mut(|memory| memory.surrender_focus(id)),
                ViewFocus::Request => ui.memory_mut(|memory| memory.request_focus(id)),
                ViewFocus::Preserve => {}
            }
        }
        ui.interact(rect, id, egui::Sense::click_and_drag())
    }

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
                session.camera_drag = None;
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
                let can_orbit = session.renderer.has_character()
                    && !navigation
                    && !menu_had_input
                    && CameraDrag::available(response);
                let camera_press = (can_orbit && session.camera_drag.is_none())
                    .then(|| CameraDrag::press(response, 0))
                    .flatten();
                let focus_on_secondary = camera_press.is_some()
                    || (navigation
                        && !menu_had_input
                        && response.clicked_by(egui::PointerButton::Secondary));
                let mouse_used = match input.sample(
                    response,
                    &mut session.renderer,
                    dimensions,
                    focus_on_secondary,
                ) {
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
                let menu_has_input = session
                    .renderer
                    .menu()
                    .is_some_and(zeph_ui::menu::Menu::captures_gameplay);
                if can_orbit && !menu_has_input && !mouse_used.button(ORBIT_BUTTON) {
                    self.preview_pending |= session.sample_camera_drag(response, camera_press)?;
                } else {
                    session.camera_drag = None;
                }
                if navigation
                    && response.hovered()
                    && !menu_had_input
                    && !menu_has_input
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
                if session.renderer.has_character() && response.hovered() && !menu_has_input {
                    let scroll = mouse_used
                        .camera_scroll
                        .unwrap_or_else(|| ui.input(|input| input.smooth_scroll_delta.y));
                    if scroll != 0.0 {
                        session.change_view(ViewCommand::Zoom {
                            distance_delta: -scroll * 0.006,
                        })?;
                        self.preview_pending = true;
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
