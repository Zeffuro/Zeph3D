use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result};
use winit::event::{DeviceId, Touch, TouchPhase, WindowEvent};
use zeph_asset::AssetId;
use zeph_input::{
    Action, ActionMap, Binding, Control, Event, Gamepads, Key, Modifiers, MouseControl,
};
use zeph_render::{GameplayItem, GameplayItems, PlayerControls, Project, SceneRenderer};
use zeph_ui::{Layer, menu::Menu};

use crate::{
    args::Args,
    input,
    input_overrides::{self, Overrides},
    preferences,
};

#[cfg(test)]
mod tests;

pub(super) struct Controls {
    path: Option<PathBuf>,
    saved: Overrides,
    effective: Option<ActionMap>,
    page: Option<PlayerControls>,
    capture: Option<Capture>,
    status: String,
    load_error: Option<String>,
}

struct Capture {
    index: usize,
    pads: Option<Gamepads>,
    touch: Option<input::Contact>,
}

pub(super) enum Captured {
    Ignore,
    Block,
    Cancel,
    Chord(Control, Modifiers),
}

impl Controls {
    pub fn load(args: &Args, project: &Project) -> Self {
        let path = (args.interactive_settings() || args.record_action_replay.is_some())
            .then(|| {
                let settings = args
                    .player_settings
                    .clone()
                    .or_else(|| preferences::project_path(&args.project, project))?;
                project
                    .scenes
                    .iter()
                    .any(|scene| scene.player_controls().is_some())
                    .then(|| input_overrides::path(&settings))
            })
            .flatten();
        let mut controls = Self {
            path,
            saved: Overrides::default(),
            effective: None,
            page: None,
            capture: None,
            status: String::new(),
            load_error: None,
        };
        if let Some(path) = controls.path.as_deref() {
            match Overrides::load(path).and_then(|saved| {
                controls.saved = saved;
                controls.saved.effective(project.input_map())
            }) {
                Ok(map) => controls.effective = Some(map),
                Err(error) => {
                    eprintln!("Player controls: {error:#}");
                    controls.load_error =
                        Some("Could not load saved controls. Project defaults active.".into());
                }
            }
        }
        controls
    }

    pub fn map<'a>(&'a self, project: &'a Project) -> &'a ActionMap {
        self.effective
            .as_ref()
            .unwrap_or_else(|| project.input_map())
    }

    pub fn scene_map<'a>(&'a self, project: &'a Project, scene: &SceneRenderer) -> &'a ActionMap {
        if scene.has_duel() {
            project.input_map()
        } else {
            self.map(project)
        }
    }

    pub fn attach(
        &mut self,
        args: &Args,
        project: &Project,
        scene: &mut SceneRenderer,
    ) -> Result<()> {
        self.page = if args.interactive_settings() {
            project.scenes[scene.scene_index()].player_controls()
        } else {
            None
        };
        self.capture = None;
        if let Some(map) = &self.effective {
            scene.refresh_input_hints(project, map)?;
        }
        if let Some((page, menu)) = self.page.zip(scene.menu_mut()) {
            menu.set_gameplay_items(page.bindings, &rows(self.map(project))?, None);
            self.status = self.load_error.clone().unwrap_or_default();
            menu.set_label(page.status, self.status_text())?;
        }
        Ok(())
    }

    pub fn capturing(&self) -> bool {
        self.capture.is_some()
    }

    pub fn cancel(&mut self) {
        if self.capture.take().is_some() {
            self.status = "Binding capture canceled".into();
        }
    }

    pub fn remove_device(&mut self, device: DeviceId) -> bool {
        let owns_device = self
            .capture
            .as_ref()
            .and_then(|capture| capture.touch.as_ref())
            .is_some_and(|contact| contact.is_from_device(device));
        if owns_device {
            self.cancel();
        }
        owns_device
    }

    pub fn poll_pad(&mut self) -> Captured {
        let Some(pads) = self
            .capture
            .as_mut()
            .and_then(|capture| capture.pads.as_mut())
        else {
            return Captured::Ignore;
        };
        let mut candidate = Captured::Ignore;
        pads.poll(|event| {
            if let Event::Button {
                control: Control::Gamepad(button),
                pressed: true,
                ..
            } = event
            {
                if button == zeph_input::GamepadControl::Back {
                    candidate = Captured::Cancel;
                } else if matches!(candidate, Captured::Ignore) {
                    candidate = Captured::Chord(Control::Gamepad(button), Modifiers::default());
                }
            }
        });
        candidate
    }

    pub fn sample(
        &mut self,
        event: &WindowEvent,
        cursor: Option<[f64; 2]>,
        menu: Option<&Menu>,
        modifiers: Modifiers,
        scale: f64,
    ) -> Captured {
        let (Some(capture), Some(page), Some(menu)) = (self.capture.as_mut(), self.page, menu)
        else {
            return Captured::Ignore;
        };
        let gamepad = capture.pads.is_some();
        let recording_touch = capture.touch.is_some();
        let in_target = |[x, y]: [f64; 2]| {
            menu.ui().items().iter().any(|item| {
                item.id == page.status
                    && item
                        .rect
                        .intersect(item.clip)
                        .contains([x as f32, y as f32])
            })
        };
        let chord = match event {
            WindowEvent::ModifiersChanged(_) => None,
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                if *is_synthetic || event.repeat || !event.state.is_pressed() {
                    return Captured::Block;
                }
                match input::keyboard_key(event.physical_key) {
                    Some(Key::Escape) => return Captured::Cancel,
                    key if !gamepad && !recording_touch => key.map(Control::Keyboard),
                    _ => None,
                }
            }
            WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } if recording_touch => {
                None
            }
            WindowEvent::MouseInput { state, button, .. } if state.is_pressed() => {
                if !cursor.is_some_and(in_target) {
                    return Captured::Cancel;
                }
                (!gamepad)
                    .then(|| input::mouse_button(*button))
                    .flatten()
                    .map(Control::Mouse)
            }
            WindowEvent::MouseInput { .. } => None,
            WindowEvent::MouseWheel { delta, .. } => {
                if gamepad || !cursor.is_some_and(in_target) {
                    return Captured::Block;
                }
                let (x, y) = input::wheel_delta(*delta);
                let [vertical, horizontal] = MouseControl::wheel(x, y);
                if x.abs() > y.abs() {
                    horizontal.or(vertical)
                } else {
                    vertical.or(horizontal)
                }
                .map(Control::Mouse)
            }
            WindowEvent::Touch(touch) => {
                let inside = touch.phase == TouchPhase::Started
                    && in_target([touch.location.x, touch.location.y]);
                return capture.sample_touch(*touch, scale, inside);
            }
            WindowEvent::Ime(_) => None,
            _ => return Captured::Ignore,
        };
        chord.map_or(Captured::Block, |control| {
            Captured::Chord(control, modifiers)
        })
    }

    pub fn finish(
        &mut self,
        result: Captured,
        project: &Project,
        scene: &mut SceneRenderer,
        input: &mut input::LiveInput,
        elapsed: Duration,
    ) {
        let Captured::Chord(control, modifiers) = result else {
            if matches!(result, Captured::Cancel) {
                self.cancel();
                input.reset_actions(elapsed);
            }
            return;
        };
        let Some(capture) = self.capture.take() else {
            return;
        };
        if let Some((_, conflict)) =
            self.map(project)
                .bindings
                .iter()
                .enumerate()
                .find(|(index, binding)| {
                    *index != capture.index
                        && binding.context == zeph_input::Context::Gameplay
                        && binding.control == control
                        && binding.modifiers == modifiers
                })
        {
            input.reset_actions(elapsed);
            self.report(anyhow::anyhow!(
                "{} is already bound to {}.",
                chord_label(*conflict),
                action_label(conflict.action)
            ));
            return;
        }
        let mut draft = self.saved.clone();
        let changed = draft
            .replace(project.input_map(), capture.index, control, modifiers)
            .and_then(|()| self.commit(draft, project, scene, input, elapsed));
        if let Err(error) = changed {
            input.reset_actions(elapsed);
            self.report(error);
        }
    }

    pub fn update(
        &mut self,
        actions: &[(Layer, AssetId)],
        project: &Project,
        scene: &mut SceneRenderer,
        input: &mut input::LiveInput,
        elapsed: Duration,
    ) -> Result<()> {
        let Some(page) = self.page else { return Ok(()) };
        let Some(menu) = scene
            .menu_mut()
            .filter(|menu| menu.ui().layer() == page.page)
        else {
            self.cancel();
            return Ok(());
        };
        for (_, action) in actions.iter().filter(|(layer, _)| *layer == page.page) {
            match action.as_str() {
                "controls/capture" if self.capture.is_none() => {
                    let found = menu
                        .ui()
                        .item_rows(page.bindings)
                        .and_then(|list| list.selected)
                        .and_then(|row| menu.ui().data_item(page.bindings, row))
                        .and_then(|item| item.id.strip_prefix("binding-"))
                        .and_then(|index| index.parse::<usize>().ok());
                    if let Some(index) = found {
                        let binding = project.input_map().bindings[index];
                        let pads = matches!(binding.control, Control::Gamepad(_)).then(|| {
                            let mut pads = Gamepads::default();
                            pads.reset();
                            pads
                        });
                        self.capture = Some(Capture {
                            index,
                            pads,
                            touch: None,
                        });
                        input.reset_actions(elapsed);
                        menu.clear_pointers();
                    } else {
                        self.status = "Select a binding to change".into();
                    }
                    break;
                }
                "controls/reset" => {
                    if let Err(error) =
                        self.commit(Overrides::default(), project, scene, input, elapsed)
                    {
                        self.report(error);
                    } else {
                        self.status = "Project controls restored".into();
                    }
                    break;
                }
                _ => {}
            }
        }
        scene
            .menu_mut()
            .expect("controls menu")
            .set_label(page.status, self.status_text())
    }

    fn status_text(&self) -> String {
        if let Some(capture) = &self.capture {
            return if capture.pads.is_some() {
                "Use a gamepad control. Back or Esc cancels."
            } else {
                "Press a key, or click, scroll, tap or drag here. Esc cancels."
            }
            .into();
        }
        if self.status.is_empty() {
            "Select a binding, then choose Change binding.".into()
        } else {
            self.status.clone()
        }
    }

    fn report(&mut self, error: anyhow::Error) {
        eprintln!("Player controls: {error:#}");
        self.status = error
            .to_string()
            .chars()
            .take(110)
            .map(|ch| {
                if ch.is_ascii_graphic() || ch == ' ' {
                    ch
                } else {
                    '?'
                }
            })
            .collect();
    }

    fn commit(
        &mut self,
        next: Overrides,
        project: &Project,
        scene: &mut SceneRenderer,
        input: &mut input::LiveInput,
        elapsed: Duration,
    ) -> Result<()> {
        let path = self
            .path
            .as_deref()
            .context("Controls preferences location unavailable")?;
        let map = next.effective(project.input_map())?;
        let rows = rows(&map)?;
        let replacement = input.with_bindings(&map, scene, elapsed)?;
        scene.refresh_input_hints(project, &map)?;
        if let Err(error) = next.save(path, &self.saved) {
            scene.refresh_input_hints(project, self.map(project))?;
            return Err(error.context("Could not save controls"));
        }
        *input = replacement;
        self.saved = next;
        self.effective = Some(map);
        self.load_error = None;
        self.status = "Controls saved".into();
        if let Some((page, menu)) = self.page.zip(scene.menu_mut()) {
            menu.set_gameplay_items(page.bindings, &rows, None);
        }
        Ok(())
    }
}

impl Capture {
    fn sample_touch(&mut self, touch: Touch, scale: f64, inside: bool) -> Captured {
        if let Some(contact) = &mut self.touch {
            if !contact.matches(touch) {
                return Captured::Block;
            }
            match touch.phase {
                TouchPhase::Moved => {
                    contact.moved(touch, scale);
                }
                TouchPhase::Ended => {
                    let contact = self.touch.take().expect("owned touch contact");
                    if let Some(control) = contact.finish(touch, scale) {
                        return Captured::Chord(Control::Touch(control), Modifiers::default());
                    }
                }
                TouchPhase::Cancelled => return Captured::Cancel,
                TouchPhase::Started => {}
            }
        } else if touch.phase == TouchPhase::Started {
            if self.pads.is_some() || !inside {
                return Captured::Cancel;
            }
            self.touch = Some(input::Contact::new(touch));
        }
        Captured::Block
    }
}

fn rows(map: &ActionMap) -> Result<GameplayItems> {
    let mut candidates: Vec<(usize, Binding)> = map
        .bindings
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, binding)| {
            input_overrides::rebindable(*binding)
                && (cfg!(any(windows, target_os = "linux"))
                    || !matches!(binding.control, Control::Gamepad(_)))
        })
        .collect();
    candidates.sort_by_key(|(_, binding)| !matches!(binding.action, Action::Named(_)));
    let rows = candidates
        .into_iter()
        .map(|(index, binding)| {
            let mut action = action_label(binding.action);
            let chord = chord_label(binding);
            action.truncate(61usize.saturating_sub(chord.len()));
            GameplayItem {
                id: format!("binding-{index}"),
                label: format!("{action} - {chord}"),
                icon: None,
            }
        })
        .collect::<Vec<_>>();
    GameplayItems::try_from(rows).map_err(anyhow::Error::msg)
}

fn action_label(action: Action) -> String {
    let mut label = action.name().replace(['_', '-'], " ");
    label[..1].make_ascii_uppercase();
    label
}

fn chord_label(binding: Binding) -> String {
    let modifiers = binding.modifiers;
    let mut parts = String::new();
    for (held, label) in [
        (modifiers.control, "Ctrl+"),
        (modifiers.shift, "Shift+"),
        (modifiers.alt, "Alt+"),
        (modifiers.logo, "Meta+"),
    ] {
        if held {
            parts.push_str(label);
        }
    }
    match binding.control {
        Control::Keyboard(key) => {
            let label = format!("{key:?}");
            parts.push_str(label.strip_prefix("Digit").unwrap_or(&label));
        }
        Control::Mouse(control) => parts.push_str(control.label()),
        Control::Gamepad(control) => parts.push_str(control.label()),
        Control::Touch(control) => parts.push_str(control.label()),
    }
    parts
}
