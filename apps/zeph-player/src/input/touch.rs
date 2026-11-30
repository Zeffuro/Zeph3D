use std::mem;

use anyhow::Result;
use winit::{
    dpi::PhysicalSize,
    event::{DeviceId, Touch, TouchPhase},
};
use zeph_input::{
    Control, Device, DeviceKind, Event, Modifiers, Router, TouchControl, TouchGesture,
};
use zeph_render::SceneRenderer;
use zeph_ui::menu::{Command, Menu, PointerPhase, TouchScope, touch_pointer_id};

use super::{LiveInput, layout_menu};

const TOUCH: Device = Device {
    kind: DeviceKind::Touch,
    id: 0,
};

pub(crate) struct Contact {
    device: DeviceId,
    id: u64,
    gesture: TouchGesture,
}

impl Contact {
    pub fn new(touch: Touch) -> Self {
        Self {
            device: touch.device_id,
            id: touch.id,
            gesture: TouchGesture::new([touch.location.x, touch.location.y]),
        }
    }

    pub fn matches(&self, touch: Touch) -> bool {
        self.is_from_device(touch.device_id) && self.id == touch.id
    }

    pub fn is_from_device(&self, device: DeviceId) -> bool {
        self.device == device
    }

    pub fn moved(&mut self, touch: Touch, scale: f64) -> [bool; 4] {
        self.gesture
            .moved([touch.location.x, touch.location.y], scale)
    }

    pub fn finish(self, touch: Touch, scale: f64) -> Option<TouchControl> {
        self.gesture
            .finish([touch.location.x, touch.location.y], scale)
    }
}

pub(super) struct Drag {
    pub(super) contact: Contact,
    directions: [bool; 4],
}

impl LiveInput {
    pub fn route_touch(
        &mut self,
        scene: &mut SceneRenderer,
        touch: Touch,
        size: PhysicalSize<u32>,
        scale: f64,
    ) -> Result<()> {
        if !self.active {
            return Ok(());
        }
        self.sync_touch_scope(scene.menu());
        if let Some(menu) = scene.menu() {
            menu.sync_router(&mut self.router)?;
        }
        if self
            .touch
            .as_ref()
            .is_some_and(|drag| drag.contact.matches(touch))
        {
            return self.advance_gesture(touch, scale);
        }

        let [x, y] = [touch.location.x, touch.location.y];
        let started = touch.phase == TouchPhase::Started;
        if started
            && !(x >= 0.0 && x < f64::from(size.width) && y >= 0.0 && y < f64::from(size.height))
        {
            return Ok(());
        }
        let phase = match touch.phase {
            TouchPhase::Started => PointerPhase::Down,
            TouchPhase::Moved => PointerPhase::Move,
            TouchPhase::Ended => PointerPhase::Up,
            TouchPhase::Cancelled => PointerPhase::Cancel,
        };
        let id = touch_pointer_id(touch.device_id, touch.id);
        let position = [x as f32, y as f32];
        if let Some(menu) = scene
            .menu_mut()
            .filter(|menu| started || menu.owns_touch_pointer(id, phase, position))
        {
            layout_menu(menu, size, scale)?;
            self.sync_touch_scope(Some(menu));
            if menu.owns_touch_pointer(id, phase, position) {
                self.menu_command_after_layout(
                    scene,
                    Command::Pointer {
                        id,
                        phase,
                        position,
                    },
                )?;
                return Ok(());
            }
        }
        if started
            && !self.composing
            && matches!(self.touch_scope, TouchScope::Gameplay | TouchScope::Menu(_))
        {
            self.touch.get_or_insert_with(|| Drag {
                contact: Contact::new(touch),
                directions: [false; 4],
            });
        }
        Ok(())
    }

    fn advance_gesture(&mut self, touch: Touch, scale: f64) -> Result<()> {
        let menu = matches!(self.touch_scope, TouchScope::Menu(_));
        match touch.phase {
            TouchPhase::Started => {}
            TouchPhase::Moved => {
                let drag = self.touch.as_mut().expect("owned touch contact");
                let directions = drag.contact.moved(touch, scale);
                if !menu {
                    let previous = mem::replace(&mut drag.directions, directions);
                    route_directions(&mut self.router, previous, directions)?;
                }
            }
            TouchPhase::Ended => {
                let drag = self.touch.take().expect("owned touch contact");
                if menu {
                    if let Some(control) = drag
                        .contact
                        .gesture
                        .finish_menu([touch.location.x, touch.location.y], scale)
                    {
                        self.router.touch_pulse(control)?;
                    }
                } else {
                    route_directions(&mut self.router, drag.directions, [false; 4])?;
                    if drag.contact.finish(touch, scale) == Some(TouchControl::Tap) {
                        self.router.touch_tap()?;
                    }
                }
            }
            TouchPhase::Cancelled => self.cancel_touch(),
        }
        Ok(())
    }

    pub(super) fn sync_touch_scope(&mut self, menu: Option<&Menu>) {
        let scope = menu.map_or_else(TouchScope::default, Menu::touch_scope);
        if self.touch_scope != scope {
            self.cancel_touch();
            if scope == TouchScope::TextEntry {
                self.router.clear_mouse();
            }
            self.touch_scope = scope;
        }
    }

    pub(super) fn cancel_touch(&mut self) {
        self.touch = None;
        self.router.clear_device(TOUCH);
    }
}

fn route_directions(router: &mut Router, previous: [bool; 4], directions: [bool; 4]) -> Result<()> {
    for ((control, previous), pressed) in TouchControl::DRAG_DIRECTIONS
        .into_iter()
        .zip(previous)
        .zip(directions)
    {
        if previous != pressed {
            router.event(Event::Button {
                device: TOUCH,
                control: Control::Touch(control),
                pressed,
                modifiers: Modifiers::default(),
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use winit::dpi::PhysicalPosition;
    use zeph_input::{Action, ActionMap, ActionName, Binding, Context};
    use zeph_render::Project;
    use zeph_ui::{Layer, menu::RecordedInput};

    use super::*;

    fn gameplay_scene() -> Result<SceneRenderer> {
        let project = Project::read_manifest(
            br#"{"version":1,"title":"Input","default_scene":"input","scenes":[
                {"id":"input","title":"Input","background":[0,0,0],
                 "geometry":{"type":"input_workshop"}}
            ]}"#
            .as_slice(),
        )?;
        SceneRenderer::new(&project, 0)
    }

    fn menu_scene(startup: &str) -> Result<(LiveInput, SceneRenderer)> {
        let name = ActionName::new("open_inventory")?;
        let mut map = ActionMap::default();
        map.named_actions.push(name);
        map.bindings.retain(|binding| {
            binding.context != Context::Menu
                || binding.control != Control::Touch(TouchControl::Right)
        });
        map.bindings.extend(
            [TouchControl::Right, TouchControl::Tap].map(|control| Binding {
                action: Action::Named(name),
                context: Context::Menu,
                control: Control::Touch(control),
                modifiers: Modifiers::default(),
            }),
        );
        map.bindings.push(Binding {
            action: Action::Jump,
            context: Context::Gameplay,
            control: Control::Touch(TouchControl::Tap),
            modifiers: Modifiers::default(),
        });
        let manifest = serde_json::json!({
            "version": 1, "title": "Touch gestures", "default_scene": "input",
            "input_bindings": map,
            "scenes": [{"id": "input", "title": "Input", "background": [0, 0, 0],
                "geometry": {"type": "input_workshop"},
                "runtime_ui": {"document": "ui/touch", "font": "texture/ui-font"}}],
            "runtime_ui_overrides": {"ui/touch": {
                "schema_version": 3, "startup_layer": startup,
                "layers": [{"layer": "title"}, {"layer": "inventory"}, {"layer": "settings"},
                    {"layer": "overlay", "policy": {"capture_pointer": true}}],
                "nodes": [
                    {"id": 1, "layer": "title", "menu_action": "open_inventory",
                        "layout": {"size": [120, 30], "offset": [20, 20]},
                        "kind": {"type": "button", "intent": {"open_page": {"page": "inventory"}}}},
                    {"id": 2, "layer": "inventory", "menu_action": "open_inventory",
                        "kind": {"type": "button", "intent": "back"}},
                    {"id": 3, "layer": "settings", "layout": {"size": [120, 30], "offset": [20, 75]},
                        "kind": {"type": "text_entry"}},
                    {"id": 4, "layer": "hud", "layout": {"size": [120, 30], "offset": [20, 20]},
                        "kind": {"type": "button", "intent": {"open_page": {"page": "overlay"}}}},
                    {"id": 5, "layer": "title", "layout": {"size": [120, 30], "offset": [180, 20]},
                        "kind": {"type": "button", "intent": "open_settings"}}
                ]
            }},
        });
        let project = Project::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
        let mut input = LiveInput::new(project.input_map(), false)?;
        input.set_active(true, Duration::ZERO);
        Ok((input, SceneRenderer::new(&project, 0)?))
    }

    fn route(
        input: &mut LiveInput,
        scene: &mut SceneRenderer,
        id: u64,
        phase: TouchPhase,
        [x, y]: [f64; 2],
    ) -> Result<()> {
        input.route_touch(
            scene,
            Touch {
                id,
                phase,
                location: PhysicalPosition::new(x, y),
                force: None,
                device_id: DeviceId::dummy(),
            },
            PhysicalSize::new(640, 360),
            1.0,
        )
    }

    #[test]
    fn player_touch_taps_pulse_once_and_incomplete_contacts_clear() -> Result<()> {
        let mut map = ActionMap::default();
        map.bindings.push(Binding {
            action: Action::Jump,
            context: Context::Gameplay,
            control: Control::Touch(TouchControl::Tap),
            modifiers: Modifiers::default(),
        });
        let mut input = LiveInput::new(&map, false)?;
        let mut scene = gameplay_scene()?;
        input.set_active(true, Duration::ZERO);
        let event = |id, phase, x| Touch {
            id,
            phase,
            location: PhysicalPosition::new(x, 0.0),
            force: None,
            device_id: DeviceId::dummy(),
        };
        let route = |input: &mut LiveInput, scene: &mut SceneRenderer, event, scale| {
            input.route_touch(scene, event, PhysicalSize::new(640, 360), scale)
        };
        route(
            &mut input,
            &mut scene,
            event(1, TouchPhase::Started, 0.0),
            2.0,
        )?;
        route(
            &mut input,
            &mut scene,
            event(2, TouchPhase::Started, 0.0),
            2.0,
        )?;
        route(
            &mut input,
            &mut scene,
            event(2, TouchPhase::Ended, 0.0),
            2.0,
        )?;
        assert_eq!(input.next_frame().players[0], Default::default());
        route(
            &mut input,
            &mut scene,
            event(1, TouchPhase::Ended, 47.0),
            2.0,
        )?;
        let pulse = &input.next_frame().players[0];
        assert!(pulse.pressed(Action::Jump) && pulse.released(Action::Jump));
        assert!(!pulse.held(Action::Jump));
        assert_eq!(input.next_frame().players[0], Default::default());

        route(
            &mut input,
            &mut scene,
            event(1, TouchPhase::Started, 0.0),
            2.0,
        )?;
        route(
            &mut input,
            &mut scene,
            event(1, TouchPhase::Ended, 48.0),
            2.0,
        )?;
        assert_eq!(input.next_frame().players[0], Default::default());

        route(
            &mut input,
            &mut scene,
            event(1, TouchPhase::Started, 0.0),
            2.0,
        )?;
        route(
            &mut input,
            &mut scene,
            event(1, TouchPhase::Moved, 48.0),
            2.0,
        )?;
        route(
            &mut input,
            &mut scene,
            event(1, TouchPhase::Ended, 0.0),
            2.0,
        )?;
        let pulse = &input.next_frame().players[0];
        assert!(pulse.pressed(Action::MoveRight) && pulse.released(Action::MoveRight));
        assert!(!pulse.pressed(Action::Jump));

        for clear in [0, 1, 2, 3] {
            route(
                &mut input,
                &mut scene,
                event(1, TouchPhase::Started, 0.0),
                1.0,
            )?;
            route(
                &mut input,
                &mut scene,
                event(1, TouchPhase::Moved, 24.0),
                1.0,
            )?;
            assert!(input.next_frame().players[0].held(Action::MoveRight));
            match clear {
                0 => route(
                    &mut input,
                    &mut scene,
                    event(1, TouchPhase::Cancelled, 24.0),
                    1.0,
                )?,
                1 => input.remove_device(DeviceId::dummy()),
                2 => input.reset_actions(Duration::ZERO),
                _ => {
                    let (_, mut modal) = menu_scene("title")?;
                    route(
                        &mut input,
                        &mut modal,
                        event(1, TouchPhase::Ended, 0.0),
                        1.0,
                    )?;
                }
            }
            route(
                &mut input,
                &mut scene,
                event(1, TouchPhase::Ended, 0.0),
                1.0,
            )?;
            assert_eq!(input.next_frame().players[0], Default::default());
        }
        Ok(())
    }

    #[test]
    fn player_menu_touch_routes_one_normalized_pulse_on_lift_before_first_redraw() -> Result<()> {
        use TouchPhase::{Ended, Moved, Started};

        let empty = [550.0, 280.0];
        let traces: &[&[(TouchPhase, [f64; 2])]] = &[
            &[(Started, empty), (Ended, empty)],
            &[(Started, empty), (Ended, [600.0, 280.0])],
            &[
                (Started, empty),
                (Moved, [600.0, 315.0]),
                (Moved, [550.0, 220.0]),
                (Ended, [35.0, 35.0]),
            ],
        ];
        for trace in traces {
            let (mut input, mut scene) = menu_scene("title")?;
            scene.menu_mut().unwrap().record_input();
            let name = Action::Named(ActionName::new("open_inventory")?);
            assert_eq!(input.router.pending().context, Context::Gameplay);
            for &(phase, point) in *trace {
                route(&mut input, &mut scene, 1, phase, point)?;
                let pending = input.router.pending();
                assert_eq!(pending.context, Context::Menu);
                assert_eq!(pending.players[0].pressed(name), phase == Ended);
                assert_eq!(pending.players[0].released(name), phase == Ended);
                assert!(!pending.players[0].held(name));
            }
            assert!(input.route_menu(&mut scene)?);
            assert!(input.route_menu(&mut scene)?);
            let menu = scene.menu_mut().unwrap();
            assert_eq!(menu.ui().layer(), Layer::named("inventory")?);
            assert!(matches!(
                menu.drain_recorded_input().collect::<Vec<_>>().as_slice(),
                [RecordedInput::Actions { frame }] if frame.players[0].pressed(name)
            ));
        }
        Ok(())
    }

    #[test]
    fn player_touch_same_context_page_change_clears_live_and_pending_gestures() -> Result<()> {
        use TouchPhase::{Ended, Moved, Started};

        for ended in [false, true] {
            let (mut input, mut scene) = menu_scene("title")?;
            scene.menu_mut().unwrap().record_input();
            route(&mut input, &mut scene, 1, Started, [550.0, 280.0])?;
            route(&mut input, &mut scene, 1, Moved, [600.0, 280.0])?;
            if ended {
                route(&mut input, &mut scene, 1, Ended, [600.0, 280.0])?;
            }
            route(&mut input, &mut scene, 2, Started, [35.0, 35.0])?;
            route(&mut input, &mut scene, 2, Moved, [-12.0, 35.0])?;
            route(&mut input, &mut scene, 2, Ended, [35.0, 35.0])?;
            if !ended {
                route(&mut input, &mut scene, 1, Ended, [600.0, 280.0])?;
            }
            input.route_menu(&mut scene)?;
            let menu = scene.menu_mut().unwrap();
            assert_eq!(menu.ui().layer(), Layer::named("inventory")?);
            let recorded: Vec<_> = menu.drain_recorded_input().collect();
            assert!(matches!(
                recorded.as_slice(),
                [
                    RecordedInput::Command {
                        command: Command::Pointer {
                            phase: PointerPhase::Down,
                            ..
                        }
                    },
                    RecordedInput::Command {
                        command: Command::Pointer {
                            phase: PointerPhase::Move,
                            ..
                        }
                    },
                    RecordedInput::Command {
                        command: Command::Pointer {
                            phase: PointerPhase::Up,
                            ..
                        }
                    },
                ]
            ));
        }
        Ok(())
    }

    #[test]
    fn player_touch_modal_pointer_and_text_ownership_and_client_bounds() -> Result<()> {
        use TouchPhase::{Ended, Moved, Started};

        let (mut input, mut scene) = menu_scene("hud")?;
        route(&mut input, &mut scene, 1, Started, [550.0, 280.0])?;
        route(&mut input, &mut scene, 1, Moved, [600.0, 280.0])?;
        assert!(input.router.pending().players[0].held(Action::MoveRight));
        route(&mut input, &mut scene, 2, Started, [35.0, 35.0])?;
        route(&mut input, &mut scene, 2, Ended, [35.0, 35.0])?;
        assert_eq!(scene.menu().unwrap().touch_scope(), TouchScope::PointerOnly);
        route(&mut input, &mut scene, 1, Ended, [600.0, 280.0])?;
        route(&mut input, &mut scene, 3, Started, [550.0, 280.0])?;
        route(&mut input, &mut scene, 3, Ended, [550.0, 280.0])?;
        assert_eq!(input.next_frame().players[0], Default::default());

        let (mut input, mut scene) = menu_scene("title")?;
        route(&mut input, &mut scene, 1, Started, [195.0, 35.0])?;
        route(&mut input, &mut scene, 1, Ended, [195.0, 35.0])?;
        assert_eq!(scene.menu().unwrap().ui().layer(), Layer::Settings);
        route(&mut input, &mut scene, 1, Started, [550.0, 280.0])?;
        route(&mut input, &mut scene, 1, Moved, [600.0, 280.0])?;
        route(&mut input, &mut scene, 2, Started, [35.0, 90.0])?;
        assert_eq!(scene.menu().unwrap().touch_scope(), TouchScope::TextEntry);
        route(&mut input, &mut scene, 1, Ended, [600.0, 280.0])?;
        route(&mut input, &mut scene, 2, Ended, [35.0, 90.0])?;
        assert!(scene.menu().unwrap().ui().editing_text());
        route(&mut input, &mut scene, 3, Started, [550.0, 280.0])?;
        route(&mut input, &mut scene, 3, Ended, [550.0, 280.0])?;
        assert!(!scene.menu().unwrap().ui().editing_text());
        assert_eq!(input.next_frame().players[0], Default::default());

        for point in [[-1.0, 10.0], [640.0, 10.0], [10.0, 360.0], [f64::NAN, 10.0]] {
            route(&mut input, &mut scene, 1, Started, point)?;
            route(&mut input, &mut scene, 1, Ended, [550.0, 280.0])?;
            assert_eq!(input.next_frame().players[0], Default::default());
        }
        Ok(())
    }
}
