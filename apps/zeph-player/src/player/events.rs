use std::time::Instant;
use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    keyboard::{KeyCode, PhysicalKey},
    window::WindowId,
};
use zeph_render::NavigationPointer;
use zeph_rhi::Extent;
use zeph_ui::menu::PointerPhase;

use crate::input::is_player_key;

use super::{
    Animation, Player, RecordedInput, as_extent, camera_orbit::CameraOrbit, controls::Captured, ui,
};

impl ApplicationHandler for Player {
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let now = Instant::now();
        if let Some((settings, output)) = self.settings.as_mut().zip(self.output.as_ref()) {
            settings.expire(&mut self.scene, &self.args, &output.window, now);
        }
        let mut wake_at = self
            .settings
            .as_ref()
            .and_then(super::settings::Screen::deadline);
        let playing_cues = self.audio.settle_cues();
        if let Some(deadline) = self.quit_after_cue {
            if !playing_cues || now >= deadline {
                events.exit();
            } else {
                events.set_control_flow(ControlFlow::WaitUntil(
                    deadline.min(now + std::time::Duration::from_millis(32)),
                ));
            }
            return;
        }
        if playing_cues {
            let deadline = now + std::time::Duration::from_millis(32);
            wake_at = Some(wake_at.map_or(deadline, |other| deadline.min(other)));
        }
        if let Some((deadline, output)) = self.pacer.deadline().zip(self.output.as_ref()) {
            if deadline > now {
                wake_at = Some(wake_at.map_or(deadline, |other| deadline.min(other)));
            } else {
                output.window.request_redraw();
            }
        }
        events.set_control_flow(wake_at.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn resumed(&mut self, events: &ActiveEventLoop) {
        self.suspended = false;
        if self.output.is_none() {
            match self.open_window(events) {
                Ok(output) => {
                    #[cfg(windows)]
                    self.latency
                        .set_ping_message(output.renderer.latency_message());
                    if let Some(timings) = &mut self.timings {
                        timings.set_reflex(output.renderer.reflex_mode());
                    }
                    if output.upscaling != zeph_render::settings::Upscaling::Off {
                        self.temporal = crate::temporal::History::new(zeph_rhi::AntiAliasing::Taa);
                    }
                    let scene = &self.project.scenes[self.scene.scene_index()];
                    self.audio.select(&self.project, scene);
                    if scene.audio().is_some() || self.recording.is_some() {
                        self.clock = Animation::new(self.clock.started.is_none());
                    }
                    self.output = Some(output);
                }
                Err(error) => self.fail(events, error),
            }
        } else if let Some(output) = &self.output {
            output.window.request_redraw();
        }
        self.refresh_input();
    }

    fn suspended(&mut self, _events: &ActiveEventLoop) {
        self.audio.pause();
        self.suspended = true;
        if let Some(output) = &mut self.output {
            output.cursor = None;
            output.character_orbit = CameraOrbit::Idle;
        }
        self.scene.update_visual_pointer(Extent::default(), None);
        self.pacer.clear();
        if let Some(log) = &mut self.frame_log {
            log.interrupt();
        }
        self.stats.reset();
        self.invalidate_temporal();
        self.refresh_input();
    }

    fn device_event(&mut self, _: &ActiveEventLoop, device: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event
            && !self.suspended
            && !self.clock.manually_paused
            && !self.controls.capturing()
            && !self
                .scene
                .menu()
                .is_some_and(zeph_ui::menu::Menu::captures_gameplay)
            && let Some(output) = self
                .output
                .as_ref()
                .filter(|output| output.focused && !output.occluded && output.window.has_focus())
            && let Some([yaw, pitch]) = output
                .character_orbit
                .relative(delta, output.window.scale_factor())
        {
            self.scene.orbit(yaw, pitch);
            if let Some(log) = &mut self.frame_log {
                log.relative_motion();
            }
            if self.pacer.deadline().is_none() {
                output.window.request_redraw();
            }
            self.record_event(RecordedInput::Orbit { yaw, pitch });
        }
        if matches!(event, DeviceEvent::Removed) {
            self.input.remove_device(device);
            self.scene.clear_script_action_input();
            if self.controls.remove_device(device) {
                self.input.reset_actions(self.clock.elapsed());
                if let Some(output) = &self.output {
                    output.window.request_redraw();
                }
            }
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(output) = &mut self.output {
            output.character_orbit = CameraOrbit::Idle;
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.quit_after_cue.is_some()
            && !matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed)
        {
            return;
        }
        let uses_action_input = self.uses_action_input();
        let runtime_ui = self.scene.menu().is_some() && self.args.frames.is_none();
        let editing_text = runtime_ui
            && self
                .scene
                .menu()
                .is_some_and(|menu| menu.ui().editing_text());
        let character = self.project.scenes[self.scene.scene_index()]
            .character()
            .is_some();
        let space_is_action = character || self.scene.uses_wasm_action_input();
        let board = self.scene.has_navigation() && self.args.frames.is_none();
        let camera_active = character
            && !self
                .scene
                .menu()
                .is_some_and(zeph_ui::menu::Menu::captures_gameplay);
        let Some(output) = self
            .output
            .as_mut()
            .filter(|output| output.window.id() == id)
        else {
            return;
        };
        let locked = output.character_orbit.grabbed();
        if matches!(
            event,
            WindowEvent::Focused(false)
                | WindowEvent::Occluded(true)
                | WindowEvent::CloseRequested
                | WindowEvent::Destroyed
        ) || matches!(event, WindowEvent::Moved(_) | WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged {..} if locked)
            || matches!(&event,
                WindowEvent::KeyboardInput { event, is_synthetic: false, .. }
                    if event.physical_key == PhysicalKey::Code(KeyCode::Escape) && event.state.is_pressed()
            )
        {
            output.character_orbit = CameraOrbit::Idle;
        } else if matches!(
            event,
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Right,
                ..
            }
        ) && let Some(origin) = output.character_orbit.release_drag()
        {
            output.cursor = Some(origin);
        }
        let captured = self.controls.sample(
            &event,
            output.cursor,
            self.scene.menu(),
            self.input.held_modifiers(),
            output.window.scale_factor(),
        );
        if !matches!(captured, Captured::Ignore) {
            if let WindowEvent::ModifiersChanged(state) = &event {
                output.shift_pressed = state.state().shift_key();
                output.control_pressed = state.state().control_key();
                self.input.capture_modifiers(state.state());
            }
            self.controls.finish(
                captured,
                &self.project,
                &mut self.scene,
                &mut self.input,
                self.clock.elapsed(),
            );
            output.window.request_redraw();
            return;
        }
        if let WindowEvent::KeyboardInput {
            event,
            is_synthetic: false,
            ..
        } = &event
            && event.physical_key == PhysicalKey::Code(KeyCode::F3)
            && !event.repeat
            && event.state.is_pressed()
            && !(uses_action_input && self.input.claims_key(event.physical_key))
        {
            self.stats.enabled = !self.stats.enabled;
            self.stats.reset();
            output.window.request_redraw();
        }
        if uses_action_input && let WindowEvent::MouseInput { state, button, .. } = &event {
            match self
                .input
                .mouse_button(*button, state.is_pressed(), editing_text)
            {
                Ok(true) => {
                    output.window.request_redraw();
                    return;
                }
                Ok(false) => {}
                Err(error) => {
                    self.fail(events, error);
                    return;
                }
            }
        }
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::Focused(focused) => {
                if let Some(log) = &mut self.frame_log {
                    log.interrupt();
                }
                output.focused = focused;
                if !focused {
                    output.cursor = None;
                    output.shift_pressed = false;
                    output.control_pressed = false;
                    if self.scene.update_visual_pointer(Extent::default(), None) {
                        output.window.request_redraw();
                    }
                }
                self.refresh_input();
            }
            WindowEvent::Resized(size) => {
                if let Some(log) = &mut self.frame_log {
                    log.interrupt();
                }
                self.stats.reset();
                if let Some(history) = &mut self.temporal {
                    history.invalidate();
                }
                self.scene.invalidate_pick_frame();
                let extent = as_extent(size);
                if !extent.has_area() || output.window.is_minimized().unwrap_or(false) {
                    output.character_orbit = CameraOrbit::Idle;
                    self.audio.pause();
                }
                output.renderer.resize(extent);
                output.window.request_redraw();
                self.refresh_input();
            }
            WindowEvent::Occluded(hidden) => {
                if let Some(log) = &mut self.frame_log {
                    log.interrupt();
                }
                output.occluded = hidden;
                if hidden {
                    output.cursor = None;
                    self.scene.update_visual_pointer(Extent::default(), None);
                    self.pacer.clear();
                    self.stats.reset();
                    if let Some(history) = &mut self.temporal {
                        history.invalidate();
                    }
                    self.audio.pause();
                    self.scene.invalidate_pick_frame();
                    output.renderer.resize(Extent::default());
                } else {
                    output.window.request_redraw();
                }
                self.refresh_input();
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } if editing_text => {
                if !is_synthetic && self.input.accepts_text_input() {
                    if event.state.is_pressed() {
                        let field = self.scene.menu().expect("active text entry").ui();
                        let command = self.input.text_command_modifier();
                        let edit = if command
                            && let Some(shortcut) =
                                ui::ClipboardShortcut::from_key(&event.logical_key)
                        {
                            if event.repeat {
                                return;
                            }
                            match output.clipboard.edit(field, shortcut) {
                                Ok(edit) => edit,
                                Err(error) => {
                                    eprintln!("Runtime UI clipboard: {error}");
                                    None
                                }
                            }
                        } else {
                            ui::text_key(&event, output.shift_pressed, command, field.text_ime())
                        };
                        if let Some(edit) = edit {
                            ui::command(
                                &mut self.input,
                                &mut self.scene,
                                &output.window,
                                zeph_ui::menu::Command::Text { edit },
                            );
                            output.window.request_redraw();
                        }
                    } else if let Err(error) = self.input.key(event.physical_key, false) {
                        self.fail(events, error);
                    }
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } if !event.repeat => {
                let key = event.physical_key;
                if uses_action_input && (is_synthetic || self.input.is_composing()) {
                    return;
                }
                let pressed = event.state == ElementState::Pressed;
                let transport = output.shift_pressed && key == PhysicalKey::Code(KeyCode::Space);
                if uses_action_input
                    && (!pressed
                        || (!transport && self.input.claims_key(key))
                        || !is_player_key(key, runtime_ui, space_is_action, output.shift_pressed))
                {
                    if let Err(error) = self.input.key(key, pressed) {
                        self.fail(events, error);
                    }
                } else if pressed {
                    self.handle_key(events, key);
                }
            }
            WindowEvent::ModifiersChanged(modifiers) if uses_action_input => {
                output.shift_pressed = modifiers.state().shift_key();
                output.control_pressed = modifiers.state().control_key();
                if let Err(error) = self.input.modifiers(modifiers.state()) {
                    self.fail(events, error);
                }
            }
            WindowEvent::Ime(ime) if uses_action_input => {
                let accepts =
                    runtime_ui && self.scene.menu().is_some_and(|menu| menu.ui().text_ime());
                let edit = accepts.then(|| ui::ime_edit(&ime)).flatten();
                self.input.ime(ime);
                self.scene.clear_script_action_input();
                if let Some(edit) = edit {
                    ui::command(
                        &mut self.input,
                        &mut self.scene,
                        &output.window,
                        zeph_ui::menu::Command::Text { edit },
                    );
                    output.window.request_redraw();
                }
            }
            WindowEvent::Touch(touch) if uses_action_input && self.args.frames.is_none() => {
                if let Err(error) = self.input.route_touch(
                    &mut self.scene,
                    touch,
                    output.window.inner_size(),
                    output.window.scale_factor(),
                ) {
                    ui::report_error(&output.window, error);
                }
                output.window.request_redraw();
            }
            WindowEvent::CursorMoved { .. } if locked => {}
            WindowEvent::CursorMoved { position, .. } => {
                if camera_active
                    && let Some(previous) = output.cursor
                    && let Some([yaw, pitch]) = output.character_orbit.absolute(
                        previous,
                        [position.x, position.y],
                        output.window.scale_factor(),
                    )
                {
                    self.scene.orbit(yaw, pitch);
                    output.window.request_redraw();
                    if let Some(recording) = &mut self.recording {
                        recording.event(RecordedInput::Orbit { yaw, pitch });
                    }
                }
                output.cursor = Some([position.x, position.y]);
                if self.scene.uses_visual_pointer() {
                    output.window.request_redraw();
                }
                if runtime_ui {
                    ui::pointer(
                        &mut self.input,
                        &mut self.scene,
                        &output.window,
                        0,
                        PointerPhase::Move,
                        [position.x as f32, position.y as f32],
                    );
                }
            }
            WindowEvent::CursorLeft { .. } => {
                output.cursor = None;
                if self.scene.uses_visual_pointer() {
                    output.window.request_redraw();
                }
                if let Some(menu) = self.scene.menu_mut() {
                    let _ = menu.command(zeph_ui::menu::Command::Pointer {
                        id: 0,
                        phase: PointerPhase::Cancel,
                        position: [-1.0; 2],
                    });
                    let _ = menu.command(zeph_ui::menu::Command::Pointer {
                        id: 0,
                        phase: PointerPhase::Hover,
                        position: [-1.0; 2],
                    });
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } if board => {
                if state.is_pressed()
                    && let Some(position) = output.cursor
                    && !self
                        .scene
                        .menu()
                        .is_some_and(zeph_ui::menu::Menu::captures_gameplay)
                {
                    let intent = if output.control_pressed && self.scene.has_baked_navigation() {
                        NavigationPointer::ToggleBlocker
                    } else {
                        NavigationPointer::Move {
                            queued: output.shift_pressed,
                        }
                    };
                    let result = self.scene.navigation_pointer_hit(
                        as_extent(output.window.inner_size()),
                        position,
                        intent,
                    );
                    match result {
                        Ok(point) => {
                            if let Some(recording) = &mut self.recording {
                                recording.event(RecordedInput::NavigationPoint { point, intent });
                            }
                        }
                        Err(error) => eprintln!("Navigation order: {error:#}"),
                    }
                    output.window.request_redraw();
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } if camera_active
                && !self.suspended
                && !self.clock.manually_paused
                && self.args.frames.is_none()
                && output.focused
                && !output.occluded
                && matches!(
                    output.character_orbit,
                    CameraOrbit::Idle | CameraOrbit::Unavailable
                )
                && CameraOrbit::pointer_free(self.scene.menu())
                && let Some(origin) = CameraOrbit::origin(&output.window, output.cursor) =>
            {
                output.character_orbit = CameraOrbit::start(
                    &output.window,
                    self.scene.camera_captures_pointer(),
                    origin,
                );
                if output.character_orbit.grabbed() {
                    output.cursor = None;
                }
            }
            WindowEvent::MouseWheel { delta, .. }
                if uses_action_input || runtime_ui || camera_active =>
            {
                let claimed = if uses_action_input {
                    match self.input.mouse_wheel(delta, editing_text) {
                        Ok(claimed) => claimed,
                        Err(error) => {
                            self.fail(events, error);
                            return;
                        }
                    }
                } else {
                    [false; 2]
                };
                if claimed.into_iter().any(|axis| axis) {
                    output.window.request_redraw();
                }
                let [vertical, _] = claimed;
                let mut handled = false;
                if !vertical
                    && runtime_ui
                    && let Some(position) = output.cursor
                {
                    let rows = match delta {
                        MouseScrollDelta::LineDelta(_, y) => -y,
                        MouseScrollDelta::PixelDelta(delta) => {
                            -(delta.y / (28.0 * output.window.scale_factor())) as f32
                        }
                    };
                    if rows.is_finite() && rows != 0.0 {
                        handled = ui::command(
                            &mut self.input,
                            &mut self.scene,
                            &output.window,
                            zeph_ui::menu::Command::Scroll {
                                position: position.map(|value| value as f32),
                                rows,
                            },
                        );
                    }
                }
                if !vertical && camera_active && !handled {
                    let delta = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y * 0.35,
                        MouseScrollDelta::PixelDelta(position) => position.y as f32 * 0.006,
                    };
                    if delta.is_finite() && delta != 0.0 {
                        self.scene.zoom(-delta);
                        self.record_event(RecordedInput::Zoom {
                            distance_delta: -delta,
                        });
                    }
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } if self.args.frames.is_none() && !locked => {
                let handled = runtime_ui && {
                    let phase = if state.is_pressed() {
                        PointerPhase::Down
                    } else {
                        PointerPhase::Up
                    };
                    let position = output.cursor.unwrap_or([-1.0; 2]);
                    ui::pointer(
                        &mut self.input,
                        &mut self.scene,
                        &output.window,
                        0,
                        phase,
                        position.map(|value| value as f32),
                    )
                };
                if !handled && state == ElementState::Pressed {
                    if board {
                        if let Some(position) = output.cursor
                            && !self
                                .scene
                                .menu()
                                .is_some_and(zeph_ui::menu::Menu::captures_gameplay)
                        {
                            let intent = NavigationPointer::Select {
                                additive: output.shift_pressed,
                            };
                            let result = self.scene.navigation_pointer_hit(
                                as_extent(output.window.inner_size()),
                                position,
                                intent,
                            );
                            match result {
                                Ok(point) => {
                                    if let Some(recording) = &mut self.recording {
                                        recording.event(RecordedInput::NavigationPoint {
                                            point,
                                            intent,
                                        });
                                    }
                                }
                                Err(error) => eprintln!("Navigation selection: {error:#}"),
                            }
                            output.window.request_redraw();
                        }
                    } else {
                        self.select_at_cursor();
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.redraw(events) {
                    self.fail(events, error);
                }
            }
            _ => {}
        }
        self.collect_recorded_menu();
    }
}
