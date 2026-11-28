use std::{env, path::PathBuf};

use winit::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::{Ime, KeyEvent, TouchPhase},
    keyboard::{Key, NamedKey},
    window::Window,
};
use zeph_render::SceneRenderer;
use zeph_ui::menu::{Command, Menu, PointerPhase};
use zeph_ui::{MAX_ENTRY_BYTES, Rect, TextEdit, TextMotion, entry_char, entry_prefix};

use crate::{args::Args, input::LiveInput};

mod clipboard;

pub(super) use clipboard::{Clipboard, Shortcut as ClipboardShortcut};

pub(super) fn configure_default(args: &Args, scene: &mut SceneRenderer) {
    if args.interactive_settings()
        && let Some(menu) = scene.menu_mut()
    {
        menu.enable_host_actions();
    }
    if args.ui_settings.is_none()
        && let Some(menu) = scene.menu_mut()
        && let Some(path) = settings_path()
        && let Err(error) = menu.configure(path)
    {
        eprintln!("Runtime UI settings: {error:#}");
    }
}

fn settings_path() -> Option<PathBuf> {
    let path = if cfg!(windows) {
        PathBuf::from(env::var_os("LOCALAPPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(env::var_os("HOME")?).join("Library/Application Support")
    } else {
        env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?
    };
    Some(path.join("zeph3d").join("runtime-ui.json"))
}

pub(super) fn report_error(window: &Window, error: anyhow::Error) {
    eprintln!("Runtime UI: {error:#}");
    window.set_title(&format!("Zeph3D | Runtime UI: {error:#}"));
}

pub(super) fn clear_pointers(scene: &mut SceneRenderer) {
    if let Some(menu) = scene.menu_mut() {
        menu.clear_pointers();
    }
}

pub(super) fn pointer(
    input: &mut LiveInput,
    scene: &mut SceneRenderer,
    window: &Window,
    id: u64,
    phase: PointerPhase,
    position: [f32; 2],
) -> bool {
    command(
        input,
        scene,
        window,
        Command::Pointer {
            id,
            phase,
            position,
        },
    )
}

pub(super) fn command(
    input: &mut LiveInput,
    scene: &mut SceneRenderer,
    window: &Window,
    command: Command,
) -> bool {
    match input.menu_command(scene, window, command) {
        Ok(handled) => handled,
        Err(error) => {
            report_error(window, error);
            true
        }
    }
}

pub(super) fn touch_phase(phase: TouchPhase) -> PointerPhase {
    match phase {
        TouchPhase::Started => PointerPhase::Down,
        TouchPhase::Moved => PointerPhase::Move,
        TouchPhase::Ended => PointerPhase::Up,
        TouchPhase::Cancelled => PointerPhase::Cancel,
    }
}

pub(super) fn text_key(
    event: &KeyEvent,
    shift: bool,
    command: bool,
    unicode: bool,
) -> Option<TextEdit> {
    let motion = match &event.logical_key {
        Key::Named(NamedKey::ArrowLeft) => TextMotion::Left,
        Key::Named(NamedKey::ArrowRight) => TextMotion::Right,
        Key::Named(NamedKey::Home) => TextMotion::Start,
        Key::Named(NamedKey::End) => TextMotion::End,
        Key::Named(NamedKey::Backspace) => return Some(TextEdit::Backspace),
        Key::Named(NamedKey::Delete) => return Some(TextEdit::Delete),
        Key::Named(NamedKey::Enter) => return Some(TextEdit::Commit),
        Key::Named(NamedKey::Escape) => return Some(TextEdit::Cancel),
        Key::Named(NamedKey::Tab) => return Some(TextEdit::Next { backwards: shift }),
        Key::Character(key) if command && key.eq_ignore_ascii_case("a") => {
            return Some(TextEdit::SelectAll);
        }
        _ => {
            let text = event.text.as_deref().filter(|_| !command)?;
            return TextEdit::from_text_input(text, unicode);
        }
    };
    Some(TextEdit::Move {
        motion,
        extend: shift,
    })
}

fn acceptable(text: &str) -> Option<&str> {
    text.chars()
        .all(entry_char)
        .then(|| entry_prefix(text, MAX_ENTRY_BYTES))
}

pub(super) fn ime_edit(ime: &Ime) -> Option<TextEdit> {
    match ime {
        Ime::Preedit(text, range) => {
            let text = acceptable(text)?;
            let cursor = range.and_then(|(start, end)| {
                let [start, end] = [start.min(text.len()), end.min(text.len())];
                (start <= end && text.is_char_boundary(start) && text.is_char_boundary(end))
                    .then_some([start, end])
            });
            Some(TextEdit::Preedit {
                text: text.to_owned(),
                cursor,
            })
        }
        Ime::Commit(text) => Some(TextEdit::ImeCommit {
            text: acceptable(text)?.to_owned(),
        }),
        Ime::Disabled => Some(TextEdit::Preedit {
            text: String::new(),
            cursor: None,
        }),
        Ime::Enabled => None,
    }
}

#[derive(Default)]
pub(super) struct ImeState {
    enabled: bool,
    caret: Option<Rect>,
}

impl ImeState {
    pub fn sync(&mut self, window: &Window, menu: Option<&Menu>, legacy: bool) {
        let caret = menu
            .and_then(|menu| menu.ui().text_ime_area())
            .map(|(_, caret)| caret);
        let enabled = legacy || caret.is_some();
        if enabled != self.enabled {
            crate::input::set_ime(window, enabled);
            self.enabled = enabled;
        }
        if caret != self.caret {
            if let Some(caret) = caret {
                let [x, y] = caret.min;
                window.set_ime_cursor_area(
                    PhysicalPosition::new(x.round() as i32, y.round() as i32),
                    PhysicalSize::new(1_u32, caret.size()[1].ceil() as u32),
                );
            }
            self.caret = caret;
        }
    }
}
