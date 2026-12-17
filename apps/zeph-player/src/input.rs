use std::{mem, time::Duration};

use anyhow::Result;
use winit::{
    dpi::PhysicalSize,
    event::{DeviceId, Ime, MouseButton, MouseScrollDelta},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
    window::Window,
};
use zeph_input::{Action, ActionMap, Gamepads, InputFrame, Key, Modifiers, MouseControl, Router};
use zeph_render::{SceneRenderer, action_replay::apply_replay_frame};
use zeph_schedule::FIXED_HZ;
use zeph_ui::menu::{Command as MenuCommand, Menu, TouchScope};

use crate::capture::fixed_time;

mod touch;

pub(super) use touch::Contact;
use touch::Drag;

const MAX_CATCH_UP_TICKS: u128 = 4;

pub(super) struct LiveInput {
    router: Router,
    gamepads: Gamepads,
    touch: Option<Drag>,
    touch_scope: TouchScope,
    mouse_buttons: u16,
    modifiers: Modifiers,
    active: bool,
    composing: bool,
    clock: TickClock,
    pub(super) steps: u8,
}

impl LiveInput {
    pub fn new(map: &ActionMap, local_duel: bool) -> Result<Self> {
        Ok(Self {
            router: if local_duel {
                Router::for_local_duel(map)?
            } else {
                Router::new(map)?
            },
            gamepads: Gamepads::default(),
            touch: None,
            touch_scope: Default::default(),
            mouse_buttons: 0,
            modifiers: Modifiers::default(),
            active: false,
            composing: false,
            clock: TickClock::default(),
            steps: 0,
        })
    }

    pub fn set_active(&mut self, active: bool, elapsed: Duration) {
        if self.active != active {
            self.reset(elapsed);
            self.active = active;
        }
    }

    pub fn set_scene_active(&mut self, scene: &mut SceneRenderer, active: bool, elapsed: Duration) {
        self.set_active(active, elapsed);
        if !active {
            scene.clear_script_action_input();
        }
    }

    fn reset(&mut self, elapsed: Duration) {
        self.router.clear();
        self.gamepads.reset();
        self.touch = None;
        self.mouse_buttons = 0;
        self.modifiers = Modifiers::default();
        self.composing = false;
        self.clock.skip_to(elapsed);
    }

    pub fn with_bindings(
        &self,
        map: &ActionMap,
        scene: &SceneRenderer,
        elapsed: Duration,
    ) -> Result<Self> {
        let mut next = Self::new(map, scene.has_duel())?;
        next.active = self.active;
        next.reset(elapsed);
        next.modifiers = self.modifiers;
        if let Some(menu) = scene.menu() {
            menu.sync_router(&mut next.router)?;
        }
        Ok(next)
    }

    pub fn reset_actions(&mut self, elapsed: Duration) {
        let modifiers = self.modifiers;
        self.reset(elapsed);
        self.modifiers = modifiers;
    }

    pub fn held_modifiers(&self) -> Modifiers {
        self.modifiers
    }

    pub fn capture_modifiers(&mut self, state: ModifiersState) {
        self.modifiers = modifiers(state);
    }

    pub fn route_menu(&mut self, scene: &mut SceneRenderer) -> Result<bool> {
        self.sync_touch_scope(scene.menu());
        if let Some(menu) = scene.menu() {
            menu.sync_router(&mut self.router)?;
        }
        if self.active {
            let mut result = Ok(());
            self.gamepads.poll_with_axes(|event| {
                if result.is_ok() {
                    result = self.router.event(event);
                }
            });
            result?;
        }
        let Some(menu) = scene.menu_mut() else {
            return Ok(false);
        };
        let handled = menu.route_actions(&mut self.router)?;
        self.sync_touch_scope(Some(menu));
        let captures = menu.captures_gameplay();
        if captures {
            scene.clear_script_action_input();
        }
        Ok(handled)
    }

    pub fn advance(
        &mut self,
        scene: &mut SceneRenderer,
        elapsed: Duration,
        consumed: bool,
    ) -> Result<Duration> {
        if scene.requires_synchronized_actor_ticks() {
            let mut time = scene.simulation_elapsed();
            if scene.menu().is_some_and(Menu::is_paused) {
                self.clock.skip_to(elapsed);
                scene.clear_script_action_input();
                return Ok(time);
            }
            let mut tick = u64::try_from(TickClock::tick(time))?;
            self.steps = self.clock.steps(elapsed) as u8;
            for _ in 0..self.steps {
                let frame = if consumed {
                    InputFrame {
                        context: zeph_input::Context::Menu,
                        ..InputFrame::default()
                    }
                } else {
                    self.next_frame()
                };
                scene.apply_action_input(&frame)?;
                tick += 1;
                time = fixed_time(tick);
                scene.advance_simulation(time)?;
            }
            return Ok(time);
        }
        if consumed {
            scene.clear_script_action_input();
            self.clock.skip_to(elapsed);
            return Ok(elapsed);
        }
        if !self.active {
            scene.clear_script_action_input();
        }
        let steps = self.clock.steps(elapsed);
        self.steps = steps as u8;
        if steps != 0 && scene.requires_input_tick_simulation() {
            let last = u64::try_from(self.clock.0)?;
            let boundary = last - steps as u64;
            // Finish earlier fixed ticks before mutating their actor poses for later input.
            if scene.prepare_gameplay_time(fixed_time(boundary))? {
                for tick in boundary + 1..=last {
                    apply_gameplay(&mut self.router, scene)?;
                    scene.advance_simulation(fixed_time(tick))?;
                }
            }
            return Ok(elapsed);
        }
        for _ in 0..steps {
            apply_gameplay(&mut self.router, scene)?;
        }
        Ok(elapsed)
    }

    pub fn recording_steps(&mut self, elapsed: Duration, skip: bool) -> u128 {
        if skip {
            self.clock.skip_to(elapsed);
            0
        } else {
            self.clock.steps(elapsed)
        }
    }

    pub fn next_frame(&mut self) -> InputFrame {
        if self.active {
            self.router.next_tick()
        } else {
            InputFrame {
                context: zeph_input::Context::Menu,
                ..InputFrame::default()
            }
        }
    }

    pub fn menu_command(
        &mut self,
        scene: &mut SceneRenderer,
        window: &Window,
        command: MenuCommand,
    ) -> Result<bool> {
        let Some(menu) = scene.menu_mut().filter(|_| self.active) else {
            return Ok(false);
        };
        layout_menu(menu, window.inner_size(), window.scale_factor())?;
        self.menu_command_after_layout(scene, command)
    }

    fn menu_command_after_layout(
        &mut self,
        scene: &mut SceneRenderer,
        command: MenuCommand,
    ) -> Result<bool> {
        let Some(menu) = scene.menu_mut() else {
            return Ok(false);
        };
        self.sync_touch_scope(Some(menu));
        let handled = menu.command(command)?;
        menu.sync_router(&mut self.router)?;
        self.sync_touch_scope(Some(menu));
        let captures = menu.captures_gameplay();
        if captures {
            scene.clear_script_action_input();
        }
        if handled && scene.needs_immediate_ui_dispatch() {
            scene.dispatch_gameplay_ui_actions()?;
            self.sync_touch_scope(scene.menu());
        }
        Ok(handled)
    }

    pub fn is_composing(&self) -> bool {
        self.composing
    }

    pub fn accepts_text_input(&self) -> bool {
        self.active && !self.composing
    }

    pub fn text_command_modifier(&self) -> bool {
        if cfg!(target_os = "macos") {
            self.modifiers.logo
        } else {
            self.modifiers.control && !self.modifiers.alt
        }
    }

    pub fn ime(&mut self, ime: Ime) {
        self.clear_desktop_input();
        self.composing = matches!(ime, Ime::Preedit(text, _) if !text.is_empty());
        if self.composing {
            self.cancel_touch();
        }
    }

    pub fn remove_device(&mut self, device: DeviceId) {
        self.clear_desktop_input();
        self.mouse_buttons = 0;
        if self
            .touch
            .as_ref()
            .is_some_and(|drag| drag.contact.is_from_device(device))
        {
            self.cancel_touch();
        }
    }

    fn clear_desktop_input(&mut self) {
        self.modifiers = Modifiers::default();
        self.router.clear_keyboards();
        self.router.clear_mouse();
    }

    pub fn modifiers(&mut self, state: ModifiersState) -> Result<()> {
        if !self.active || self.composing {
            return Ok(());
        }
        self.modifiers = modifiers(state);
        self.router.keyboard_modifiers(self.modifiers)?;
        self.router.mouse_modifiers(self.modifiers)
    }

    pub fn key(&mut self, key: PhysicalKey, pressed: bool) -> Result<()> {
        if !self.active || self.composing {
            return Ok(());
        }
        if let Some(key) = keyboard_key(key) {
            self.router.keyboard_button(key, pressed, self.modifiers)?;
        }
        Ok(())
    }

    pub fn claims_key(&self, key: PhysicalKey) -> bool {
        keyboard_key(key).is_some_and(|key| {
            self.router
                .keyboard_binding(key, self.modifiers)
                .is_some_and(|action| {
                    matches!(key, Key::Equal | Key::Minus | Key::F3)
                        || matches!(action, Action::Named(_))
                })
        })
    }

    pub fn mouse_button(
        &mut self,
        button: MouseButton,
        pressed: bool,
        editing_text: bool,
    ) -> Result<bool> {
        let Some(control) = mouse_button(button) else {
            return Ok(false);
        };
        let bit = 1 << control as u16;
        let owned = self.mouse_buttons & bit != 0;
        if !self.active {
            return Ok(false);
        }
        if pressed {
            if owned {
                return Ok(true);
            }
            if self.composing
                || editing_text
                || !self.router.has_mouse_binding(control, self.modifiers)
            {
                return Ok(false);
            }
            self.router.mouse_button(control, true, self.modifiers)?;
            self.mouse_buttons |= bit;
        } else if owned {
            self.router.mouse_button(control, false, self.modifiers)?;
            self.mouse_buttons &= !bit;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    pub fn mouse_wheel(
        &mut self,
        delta: MouseScrollDelta,
        editing_text: bool,
    ) -> Result<[bool; 2]> {
        let mut claimed = [false; 2];
        if !self.active || self.composing || editing_text {
            return Ok(claimed);
        }
        let (x, y) = wheel_delta(delta);
        for (claimed, control) in claimed.iter_mut().zip(MouseControl::wheel(x, y)) {
            if let Some(control) = control
                && self.router.has_mouse_binding(control, self.modifiers)
            {
                self.router.mouse_wheel(control, self.modifiers)?;
                *claimed = true;
            }
        }
        Ok(claimed)
    }
}

fn layout_menu(menu: &mut Menu, size: PhysicalSize<u32>, scale: f64) -> Result<()> {
    menu.set_pixel_scale(scale as f32);
    menu.layout([size.width as f32, size.height as f32], [0.0; 4])
}

pub(super) fn apply_tick(
    router: &mut Router,
    scene: &mut SceneRenderer,
) -> Result<(InputFrame, bool)> {
    if let Some(menu) = scene.menu() {
        menu.sync_router(router)?;
    }
    let frame = router.next_tick();
    let gameplay = apply_replay_frame(&frame, scene)?;
    if let Some(menu) = scene.menu() {
        menu.sync_router(router)?;
    }
    Ok((frame, gameplay))
}

fn apply_gameplay(router: &mut Router, scene: &mut SceneRenderer) -> Result<()> {
    scene.apply_action_input(&router.next_tick())
}

pub(super) fn is_player_key(
    key: PhysicalKey,
    runtime_ui: bool,
    space_is_action: bool,
    shift: bool,
) -> bool {
    if shift && key == PhysicalKey::Code(KeyCode::Space) {
        return true;
    }
    if runtime_ui {
        return key == PhysicalKey::Code(KeyCode::Tab);
    }
    if space_is_action && key == PhysicalKey::Code(KeyCode::Space) {
        return false;
    }
    matches!(
        key,
        PhysicalKey::Code(
            KeyCode::Escape
                | KeyCode::Tab
                | KeyCode::Space
                | KeyCode::Equal
                | KeyCode::NumpadAdd
                | KeyCode::Minus
                | KeyCode::NumpadSubtract
        )
    )
}

pub(super) fn set_ime(window: &Window, enabled: bool) {
    if cfg!(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos"
    )) {
        window.set_ime_allowed(enabled);
    }
}

#[derive(Default)]
struct TickClock(u128);

impl TickClock {
    fn skip_to(&mut self, elapsed: Duration) {
        self.0 = Self::tick(elapsed);
    }

    fn steps(&mut self, elapsed: Duration) -> u128 {
        let tick = Self::tick(elapsed);
        let previous = mem::replace(&mut self.0, tick);
        tick.saturating_sub(previous).min(MAX_CATCH_UP_TICKS)
    }

    fn tick(elapsed: Duration) -> u128 {
        elapsed.as_nanos() * u128::from(FIXED_HZ) / 1_000_000_000
    }
}

pub(super) fn modifiers(state: ModifiersState) -> Modifiers {
    Modifiers {
        shift: state.shift_key(),
        control: state.control_key(),
        alt: state.alt_key(),
        logo: state.super_key(),
    }
}

pub(super) fn mouse_button(button: MouseButton) -> Option<MouseControl> {
    Some(match button {
        MouseButton::Left => MouseControl::Left,
        MouseButton::Right => MouseControl::Right,
        MouseButton::Middle => MouseControl::Middle,
        MouseButton::Back => MouseControl::Back,
        MouseButton::Forward => MouseControl::Forward,
        MouseButton::Other(_) => return None,
    })
}

pub(super) fn wheel_delta(delta: MouseScrollDelta) -> (f64, f64) {
    match delta {
        MouseScrollDelta::LineDelta(x, y) => (f64::from(x), f64::from(y)),
        MouseScrollDelta::PixelDelta(position) => (position.x, position.y),
    }
}

pub(super) fn keyboard_key(key: PhysicalKey) -> Option<Key> {
    let PhysicalKey::Code(code) = key else {
        return None;
    };
    Some(match code {
        KeyCode::KeyA => Key::A,
        KeyCode::KeyB => Key::B,
        KeyCode::KeyC => Key::C,
        KeyCode::KeyD => Key::D,
        KeyCode::KeyE => Key::E,
        KeyCode::KeyF => Key::F,
        KeyCode::KeyG => Key::G,
        KeyCode::KeyH => Key::H,
        KeyCode::KeyI => Key::I,
        KeyCode::KeyJ => Key::J,
        KeyCode::KeyK => Key::K,
        KeyCode::KeyL => Key::L,
        KeyCode::KeyM => Key::M,
        KeyCode::KeyN => Key::N,
        KeyCode::KeyO => Key::O,
        KeyCode::KeyP => Key::P,
        KeyCode::KeyQ => Key::Q,
        KeyCode::KeyR => Key::R,
        KeyCode::KeyS => Key::S,
        KeyCode::KeyT => Key::T,
        KeyCode::KeyU => Key::U,
        KeyCode::KeyV => Key::V,
        KeyCode::KeyW => Key::W,
        KeyCode::KeyX => Key::X,
        KeyCode::KeyY => Key::Y,
        KeyCode::KeyZ => Key::Z,
        KeyCode::Digit0 => Key::Digit0,
        KeyCode::Digit1 => Key::Digit1,
        KeyCode::Digit2 => Key::Digit2,
        KeyCode::Digit3 => Key::Digit3,
        KeyCode::Digit4 => Key::Digit4,
        KeyCode::Digit5 => Key::Digit5,
        KeyCode::Digit6 => Key::Digit6,
        KeyCode::Digit7 => Key::Digit7,
        KeyCode::Digit8 => Key::Digit8,
        KeyCode::Digit9 => Key::Digit9,
        KeyCode::ArrowLeft => Key::ArrowLeft,
        KeyCode::ArrowRight => Key::ArrowRight,
        KeyCode::ArrowUp => Key::ArrowUp,
        KeyCode::ArrowDown => Key::ArrowDown,
        KeyCode::Space => Key::Space,
        KeyCode::Enter => Key::Enter,
        KeyCode::Escape => Key::Escape,
        KeyCode::Tab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::F1 => Key::F1,
        KeyCode::F2 => Key::F2,
        KeyCode::F3 => Key::F3,
        KeyCode::F4 => Key::F4,
        KeyCode::F5 => Key::F5,
        KeyCode::F6 => Key::F6,
        KeyCode::F7 => Key::F7,
        KeyCode::F8 => Key::F8,
        KeyCode::F9 => Key::F9,
        KeyCode::F10 => Key::F10,
        KeyCode::F11 => Key::F11,
        KeyCode::F12 => Key::F12,
        KeyCode::Insert => Key::Insert,
        KeyCode::Backquote => Key::Backquote,
        KeyCode::Backslash => Key::Backslash,
        KeyCode::BracketLeft => Key::BracketLeft,
        KeyCode::BracketRight => Key::BracketRight,
        KeyCode::Comma => Key::Comma,
        KeyCode::Equal => Key::Equal,
        KeyCode::IntlBackslash => Key::IntlBackslash,
        KeyCode::Minus => Key::Minus,
        KeyCode::Period => Key::Period,
        KeyCode::Quote => Key::Quote,
        KeyCode::Semicolon => Key::Semicolon,
        KeyCode::Slash => Key::Slash,
        KeyCode::F13 => Key::F13,
        KeyCode::F14 => Key::F14,
        KeyCode::F15 => Key::F15,
        KeyCode::F16 => Key::F16,
        KeyCode::F17 => Key::F17,
        KeyCode::F18 => Key::F18,
        KeyCode::F19 => Key::F19,
        KeyCode::F20 => Key::F20,
        KeyCode::F21 => Key::F21,
        KeyCode::F22 => Key::F22,
        KeyCode::F23 => Key::F23,
        KeyCode::F24 => Key::F24,
        KeyCode::F25 => Key::F25,
        KeyCode::F26 => Key::F26,
        KeyCode::F27 => Key::F27,
        KeyCode::F28 => Key::F28,
        KeyCode::F29 => Key::F29,
        KeyCode::F30 => Key::F30,
        KeyCode::F31 => Key::F31,
        KeyCode::F32 => Key::F32,
        KeyCode::F33 => Key::F33,
        KeyCode::F34 => Key::F34,
        KeyCode::F35 => Key::F35,
        _ => return None,
    })
}

#[cfg(test)]
mod camera_heading_tests;

#[cfg(test)]
mod tests {
    use winit::{
        dpi::PhysicalPosition,
        event::{Touch, TouchPhase},
    };
    use zeph_input::{Control, Event};

    use super::*;

    #[test]
    fn a_live_hitch_and_captured_input_keep_character_and_animator_ticks_together() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let directory = tempfile::tempdir()?;
        let asset = "assets/anim/gltf-signal-arm.zasset";
        std::fs::create_dir_all(directory.path().join("assets/anim"))?;
        std::fs::copy(root.join(asset), directory.path().join(asset))?;
        let manifest = directory.path().join("project.json");
        std::fs::write(&manifest, br#"{
            "version":1,"title":"Character clock","default_scene":"main","scenes":[{
                "id":"main","title":"Main","background":[0,0,0],"geometry":{
                    "type":"entities","character":{"actor":"actor","colliders":[{"entity":"floor"}]},
                    "entities":[
                        {"id":"floor","name":"Floor","transform":{"translation":[0,-0.2,0],"scale":[5,0.2,5]}},
                        {"id":"actor","name":"Actor","visual":{"type":"skinned","asset":"anim/gltf-signal-arm"},
                         "components":[{"type":"zeph/animation-state-machine","version":1,"fields":{
                             "initial":"Idle","states":[{"name":"Idle","clip":"Wide Sweep","looping":true},
                                 {"name":"Air","clip":"Counter Signal","looping":true}],
                             "transitions":[{"from":"Idle","to":"Air","when":{"type":"controller_grounded","grounded":false}}]
                         }}]}
                    ]
                }
            }]
        }"#)?;
        let project = zeph_render::Project::load_manifest(&manifest)?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        let mut input = LiveInput::new(project.input_map(), false)?;
        input.set_scene_active(&mut scene, true, Duration::ZERO);
        assert_eq!(
            input.advance(&mut scene, fixed_time(20), false)?,
            fixed_time(4)
        );
        assert_eq!(scene.character_snapshot().unwrap().tick, 4);
        let (_, seconds) = scene.animation_machine_state("actor").unwrap();
        assert!((seconds - 4.0 / FIXED_HZ as f32).abs() < 1e-6);
        input.key(PhysicalKey::Code(KeyCode::Space), true)?;
        assert_eq!(
            input.advance(&mut scene, fixed_time(21), false)?,
            fixed_time(5)
        );
        assert_eq!(scene.character_snapshot().unwrap().tick, 5);
        assert_eq!(scene.animation_machine_state("actor").unwrap().0, "Air");
        let y = scene.character_snapshot().unwrap().feet[1];
        assert_eq!(
            input.advance(&mut scene, fixed_time(22), true)?,
            fixed_time(6)
        );
        let actor = scene.character_snapshot().unwrap();
        assert_eq!(actor.tick, 6);
        assert!(actor.feet[1] > y);
        assert_eq!(scene.animation_machine_state("actor").unwrap().0, "Air");
        Ok(())
    }

    #[test]
    fn batched_gameplay_ticks_use_each_moving_entity_birth_pose() -> Result<()> {
        use std::path::Path;
        use zeph_render::editing::{EditCommand, EditSession};

        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut session = EditSession::load(&path)?;
        session.execute(EditCommand::CreateEntity {
            scene: "root-motion-course".into(),
            entity: serde_json::from_value(serde_json::json!({
                "id": "burst-rig", "name": "Burst rig", "parent": "actor", "visual": {
                    "type": "skinned", "asset": "anim/root-stride", "markers": [
                        {"clip":0,"time_ms":1,"name":"first","burst":{"joint":0,"count":2}},
                        {"clip":0,"time_ms":45,"name":"second","burst":{"joint":0,"count":2}}
                    ]
                }
            }))?,
        })?;
        let project = session.project();
        let index = project.scene_index(Some("root-motion-course"))?;
        let extent = zeph_rhi::Extent {
            width: 640,
            height: 400,
        };
        let sample = |ticks: &[u64]| -> Result<_> {
            let mut scene = SceneRenderer::new(project, index)?;
            let mut input = LiveInput::new(project.input_map(), false)?;
            input.set_active(true, Duration::ZERO);
            input.key(PhysicalKey::Code(KeyCode::KeyW), true)?;
            for &tick in ticks {
                input.advance(&mut scene, fixed_time(tick), false)?;
                scene.frame_at_current_pose(project, extent, fixed_time(tick))?;
            }
            let events = scene.entity_animation_events().unwrap();
            assert_eq!(events.tick, 4);
            assert_eq!(events.tracks[0].events.bursts.unwrap().active, 4);
            let frame = scene.frame_at_current_pose(project, extent, fixed_time(4))?;
            assert_eq!(frame.particle_count(), 4);
            Ok(frame.projected_positions().collect::<Vec<_>>())
        };
        assert_eq!(sample(&[4])?, sample(&[1, 2, 3, 4])?);
        Ok(())
    }

    #[test]
    fn character_jump_and_paused_transport_have_distinct_keys() {
        let space = PhysicalKey::Code(KeyCode::Space);
        for runtime_ui in [false, true] {
            assert!(!is_player_key(space, runtime_ui, true, false));
            assert!(is_player_key(space, runtime_ui, true, true));
        }
        assert!(is_player_key(space, false, false, false));
        assert!(!is_player_key(space, true, false, false));
    }

    #[test]
    fn mapped_punctuation_and_f3_take_precedence_over_player_shortcuts() -> Result<()> {
        use zeph_input::{Binding, Context};

        let mut map = ActionMap::default();
        let mut input = LiveInput::new(&map, false)?;
        input.set_active(true, Duration::ZERO);
        let controls = [
            (Key::Equal, KeyCode::Equal),
            (Key::Minus, KeyCode::Minus),
            (Key::F3, KeyCode::F3),
        ];
        for (key, code) in controls {
            assert!(!input.claims_key(PhysicalKey::Code(code)));
            map.bindings.push(Binding {
                action: Action::Jump,
                context: Context::Gameplay,
                control: Control::Keyboard(key),
                modifiers: Modifiers::default(),
            });
        }

        let mut input = LiveInput::new(&map, false)?;
        input.set_active(true, Duration::ZERO);
        for (_, code) in controls {
            let key = PhysicalKey::Code(code);
            assert!(input.claims_key(key));
            input.key(key, true)?;
            input.key(key, false)?;
            let frame = input.next_frame();
            assert!(frame.players[0].pressed(Action::Jump));
            assert!(frame.players[0].released(Action::Jump));
        }
        assert!(!input.claims_key(PhysicalKey::Code(KeyCode::Space)));
        assert!(!input.claims_key(PhysicalKey::Code(KeyCode::Escape)));
        Ok(())
    }

    #[test]
    fn mouse_button_keeps_its_press_owner_until_release() -> Result<()> {
        use zeph_input::{Binding, Context};

        let mut map = ActionMap::default();
        map.bindings.push(Binding {
            action: Action::Jump,
            context: Context::Gameplay,
            control: Control::Mouse(MouseControl::Right),
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        });
        let mut input = LiveInput::new(&map, false)?;
        input.set_active(true, Duration::ZERO);
        assert!(!input.mouse_button(MouseButton::Right, true, false)?);
        input.modifiers(ModifiersState::SHIFT)?;
        assert!(!input.mouse_button(MouseButton::Right, false, false)?);
        assert_eq!(input.next_frame().players[0], Default::default());

        assert!(input.mouse_button(MouseButton::Right, true, false)?);
        let pressed = &input.next_frame().players[0];
        assert!(pressed.pressed(Action::Jump) && pressed.held(Action::Jump));
        input.modifiers(ModifiersState::empty())?;
        assert!(input.next_frame().players[0].released(Action::Jump));
        input.router.event(Event::SetContext {
            context: Context::Menu,
        })?;
        assert!(input.mouse_button(MouseButton::Right, false, false)?);
        assert_eq!(input.next_frame().players[0], Default::default());
        Ok(())
    }

    #[test]
    fn mouse_wheel_claims_only_bound_axes_and_respects_text_and_focus() -> Result<()> {
        use zeph_input::{Binding, Context};

        let mut map = ActionMap::default();
        map.bindings.push(Binding {
            action: Action::Jump,
            context: Context::Gameplay,
            control: Control::Mouse(MouseControl::WheelLeft),
            modifiers: Modifiers::default(),
        });
        let mut input = LiveInput::new(&map, false)?;
        let delta = MouseScrollDelta::LineDelta(2.0, 1.0);
        assert_eq!(input.mouse_wheel(delta, false)?, [false, false]);
        input.set_active(true, Duration::ZERO);
        assert_eq!(input.mouse_wheel(delta, true)?, [false, false]);
        assert_eq!(input.mouse_wheel(delta, false)?, [false, true]);
        let pulse = &input.next_frame().players[0];
        assert!(pulse.pressed(Action::Jump) && pulse.released(Action::Jump));
        assert!(!pulse.held(Action::Jump));
        assert_eq!(input.next_frame().players[0], Default::default());

        assert_eq!(input.mouse_wheel(delta, false)?, [false, true]);
        input.set_active(false, Duration::ZERO);
        assert_eq!(input.next_frame().players[0], Default::default());
        Ok(())
    }

    #[test]
    fn clock_consumes_each_fixed_step_once_and_discards_excess_debt() {
        let mut clock = TickClock::default();
        assert_eq!(clock.steps(fixed_time(0)), 0);
        assert_eq!(clock.steps(fixed_time(1)), 1);
        assert_eq!(clock.steps(fixed_time(1)), 0);
        assert_eq!(clock.steps(fixed_time(19)), 4);
        assert_eq!(clock.steps(fixed_time(19)), 0);
        clock.skip_to(fixed_time(30));
        assert_eq!(clock.steps(fixed_time(30)), 0);
        assert_eq!(clock.steps(fixed_time(31)), 1);
    }

    #[test]
    fn touch_lift_preserves_short_tap_and_cancel_clears_it() -> Result<()> {
        let mut input = LiveInput::new(&ActionMap::default(), false)?;
        let project = zeph_render::Project::read_manifest(
            br#"{"version":1,"title":"Input","default_scene":"input","scenes":[
                {"id":"input","title":"Input","background":[0,0,0],
                 "geometry":{"type":"input_workshop"}}
            ]}"#
            .as_slice(),
        )?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        input.set_active(true, Duration::ZERO);
        let size = PhysicalSize::new(640, 360);
        let touch = |phase, x, y| Touch {
            device_id: DeviceId::dummy(),
            phase,
            location: PhysicalPosition::new(x, y),
            force: None,
            id: 8,
        };
        for end in [TouchPhase::Ended, TouchPhase::Cancelled] {
            input.route_touch(
                &mut scene,
                touch(TouchPhase::Started, 80.0, 60.0),
                size,
                2.0,
            )?;
            input.route_touch(&mut scene, touch(TouchPhase::Moved, 120.0, 20.0), size, 2.0)?;
            assert_eq!(input.router.pending().players[0].movement(), [0.0, 0.0]);
            input.route_touch(&mut scene, touch(TouchPhase::Moved, 129.0, 11.0), size, 2.0)?;
            input.route_touch(&mut scene, touch(end, 129.0, 11.0), size, 2.0)?;
            let movement = if end == TouchPhase::Ended {
                [1.0, -1.0]
            } else {
                [0.0, 0.0]
            };
            assert_eq!(input.router.next_tick().players[0].movement(), movement);
            assert_eq!(input.router.next_tick().players[0].movement(), [0.0, 0.0]);
        }
        Ok(())
    }

    #[test]
    fn ime_and_focus_loss_clear_held_actions_and_pending_edges() -> Result<()> {
        let mut input = LiveInput::new(&ActionMap::default(), false)?;
        let right = PhysicalKey::Code(KeyCode::KeyD);
        input.set_active(true, Duration::ZERO);
        input.key(right, true)?;
        assert_eq!(input.router.pending().players[0].movement(), [1.0, 0.0]);

        input.ime(Ime::Preedit("d".to_owned(), None));
        assert!(input.is_composing());
        assert_eq!(input.router.next_tick().players[0].movement(), [0.0, 0.0]);

        input.ime(Ime::Disabled);
        assert!(!input.is_composing());
        input.key(right, true)?;
        input.set_active(false, fixed_time(1));
        input.key(right, true)?;
        input.set_active(true, fixed_time(2));
        assert_eq!(input.router.next_tick().players[0].movement(), [0.0, 0.0]);
        Ok(())
    }

    #[cfg(feature = "luau")]
    #[test]
    fn losing_focus_clears_script_input_before_resumed_simulation() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let assets = directory.path().join("assets/script");
        std::fs::create_dir_all(&assets)?;
        std::fs::write(
            assets.join("input.luau"),
            r#"
            return function(_, _, _, _, gameplay)
                local signal = gameplay.actions[1].signal
                if signal and signal.held then
                    return {}, {integers = {count = gameplay.integers.count + 1}}
                end
                return {}
            end
        "#,
        )?;
        std::fs::write(directory.path().join("project.json"), br#"{
            "version":1,"title":"Focus input","default_scene":"input",
            "input_bindings":{"named_actions":["signal"],"bindings":[
                {"action":{"named":"signal"},"context":"gameplay","control":{"keyboard":"b"}}
            ]},
            "scenes":[{"id":"input","title":"Input","background":[0,0,0],
                "geometry":{"type":"entities","gameplay_values":{"count":0},"entities":[
                    {"id":"actor","name":"Actor","visual":{"type":"cube"},"components":[
                        {"type":"zeph/luau-script","version":1,"fields":{"source":"script/input","speed":1},"required":true}
                    ]}
                ]}
            }]
        }"#)?;
        let project = zeph_render::Project::load(directory.path())?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        let mut input = LiveInput::new(project.input_map(), false)?;
        input.set_scene_active(&mut scene, true, Duration::ZERO);
        input.key(PhysicalKey::Code(KeyCode::KeyB), true)?;
        scene.apply_action_input(&input.next_frame())?;
        scene.advance_simulation(fixed_time(1))?;
        assert_eq!(scene.gameplay_integer_snapshot().unwrap()["count"], 1);

        input.set_scene_active(&mut scene, false, fixed_time(1));
        input.set_scene_active(&mut scene, true, fixed_time(3));
        input.advance(&mut scene, fixed_time(4), false)?;
        assert_eq!(scene.gameplay_integer_snapshot().unwrap()["count"], 1);
        assert!(scene.entity_script_fault("actor").is_none());
        Ok(())
    }

    #[test]
    fn duel_keyboard_clears_both_seats_on_ime_focus_loss_and_removal() -> Result<()> {
        let mut input = LiveInput::new(&ActionMap::default(), true)?;
        let keys = [KeyCode::KeyD, KeyCode::KeyK];
        input.set_active(true, Duration::ZERO);
        for clear in [0, 1, 2] {
            for key in keys {
                input.key(PhysicalKey::Code(key), true)?;
            }
            let pending = input.router.pending();
            assert!(pending.players[0].held(Action::MoveRight));
            assert!(pending.players[1].pressed(Action::Ability));
            match clear {
                0 => {
                    input.ime(Ime::Preedit("k".to_owned(), None));
                    for key in keys {
                        input.key(PhysicalKey::Code(key), true)?;
                    }
                    assert_eq!(input.router.pending(), InputFrame::default());
                    input.ime(Ime::Disabled);
                }
                1 => {
                    input.set_active(false, fixed_time(1));
                    for key in keys {
                        input.key(PhysicalKey::Code(key), true)?;
                    }
                    input.set_active(true, fixed_time(2));
                }
                _ => input.remove_device(DeviceId::dummy()),
            }
            assert_eq!(input.router.next_tick(), InputFrame::default());
        }
        Ok(())
    }
}
