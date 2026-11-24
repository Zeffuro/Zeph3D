use std::{
    collections::BTreeMap,
    fs::File,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use serde::{Deserialize, Serialize};

use super::{
    ERROR, Editor,
    actions::{
        CLOSE_ACTIVE_SCENE_TAB, CREATE_SCENE, DUPLICATE, FIND, FRAME_SELECTION, NEXT_SCENE_TAB,
        PLAY_PAUSE, PLAY_START, PLAY_STEP, PLAY_STOP, PREVIOUS_SCENE_TAB, REDO, RENAME,
        RUN_CURRENT_SCENE, RUN_SPECIFIC_SCENE, SAVE, SAVE_COPY, TOOL_MOVE, TOOL_ROTATE, TOOL_SCALE,
        TOOL_SELECT, UNDO, action_label,
    },
};

const FILE: &str = ".zeph-editor-keymap.json";
const VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 8192;
const DEFAULTS: [(&str, &str); 22] = [
    (FIND, "Command+Shift+A"),
    (PLAY_START, "F5"),
    (PLAY_STOP, "Shift+F5"),
    (PLAY_PAUSE, "F6"),
    (PLAY_STEP, "F7"),
    (RUN_CURRENT_SCENE, "Shift+F6"),
    (RUN_SPECIFIC_SCENE, "Ctrl+Shift+F5"),
    (FRAME_SELECTION, "F"),
    (UNDO, "Command+Z"),
    (REDO, "Command+Shift+Z"),
    (RENAME, "F2"),
    (DUPLICATE, "Command+D"),
    (SAVE, "Command+S"),
    (SAVE_COPY, "Command+Shift+S"),
    (CREATE_SCENE, "Command+N"),
    (NEXT_SCENE_TAB, "Ctrl+Tab"),
    (PREVIOUS_SCENE_TAB, "Ctrl+Shift+Tab"),
    (CLOSE_ACTIVE_SCENE_TAB, "Command+Shift+W"),
    (TOOL_SELECT, "Q"),
    (TOOL_MOVE, "W"),
    (TOOL_ROTATE, "E"),
    (TOOL_SCALE, "R"),
];

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Shortcuts {
    version: u32,
    bindings: BTreeMap<String, String>,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            version: VERSION,
            bindings: DEFAULTS
                .into_iter()
                .map(|(action, chord)| (action.to_owned(), chord.to_owned()))
                .collect(),
        }
    }
}

impl Shortcuts {
    fn read(path: &Path) -> Result<Self> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "Shortcut file is too large"
        );
        serde_json::from_slice(&bytes).context("Read keyboard shortcuts")
    }

    fn compile(&self) -> Result<BTreeMap<String, KeyboardShortcut>> {
        ensure!(
            self.version == VERSION,
            "Unsupported keyboard shortcut version"
        );
        let mut used = BTreeMap::<String, KeyboardShortcut>::new();
        for (action, chord) in &self.bindings {
            let label =
                action_label(action).with_context(|| format!("Unknown action {action:?}"))?;
            if chord.trim().is_empty() {
                continue;
            }
            let shortcut = parse_chord(chord).with_context(|| format!("{label} shortcut"))?;
            if let Some((other, _)) = used.iter().find(|(_, bound)| **bound == shortcut) {
                let other = action_label(other).expect("known action");
                anyhow::bail!("{label} conflicts with {other}");
            }
            used.insert(action.clone(), shortcut);
        }
        Ok(used)
    }

    fn write(&self, path: &Path) -> Result<()> {
        let parent = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(path)
            .with_context(|| format!("Install {}", path.display()))?;
        Ok(())
    }
}

fn parse_chord(chord: &str) -> Result<KeyboardShortcut> {
    let mut keys = chord.split('+').map(str::trim);
    let key = keys
        .next_back()
        .and_then(Key::from_name)
        .context("Unknown key")?;
    let mut modifiers = Modifiers::NONE;
    for modifier in keys {
        let modifier = match modifier.to_ascii_lowercase().as_str() {
            "command" | "cmd" | "ctrl" => Modifiers::COMMAND,
            "shift" => Modifiers::SHIFT,
            "alt" | "option" => Modifiers::ALT,
            _ => anyhow::bail!("Unknown modifier {modifier:?}"),
        };
        ensure!(!modifiers.contains(modifier), "Repeated modifier");
        modifiers |= modifier;
    }
    ensure!(key != Key::Escape, "Escape is reserved for cancellation");
    Ok(KeyboardShortcut::new(modifiers, key))
}

pub(super) struct Keymap {
    path: PathBuf,
    current: Shortcuts,
    compiled: BTreeMap<String, KeyboardShortcut>,
    draft: Option<Shortcuts>,
    error: Option<String>,
}

impl Keymap {
    pub fn load(root: &Path) -> (Self, Option<anyhow::Error>) {
        let path = root.join(FILE);
        let loaded = Shortcuts::read(&path).and_then(|mut current| {
            let mut compiled = current.compile()?;
            for (action, chord) in DEFAULTS {
                if matches!(
                    action,
                    DUPLICATE
                        | CREATE_SCENE
                        | TOOL_SELECT
                        | TOOL_MOVE
                        | TOOL_ROTATE
                        | TOOL_SCALE
                        | NEXT_SCENE_TAB
                        | PREVIOUS_SCENE_TAB
                        | CLOSE_ACTIVE_SCENE_TAB
                        | PLAY_STEP
                        | RUN_CURRENT_SCENE
                        | RUN_SPECIFIC_SCENE
                ) && !current.bindings.contains_key(action)
                {
                    let shortcut = parse_chord(chord)?;
                    if !compiled.values().any(|bound| *bound == shortcut) {
                        current.bindings.insert(action.into(), chord.into());
                        compiled.insert(action.into(), shortcut);
                    }
                }
            }
            Ok((compiled, current))
        });
        let (compiled, current, error) = match loaded {
            Ok((compiled, current)) => (compiled, current, None),
            Err(error) => {
                let current = Shortcuts::default();
                (
                    current.compile().expect("default shortcuts"),
                    current,
                    Some(error),
                )
            }
        };
        (
            Self {
                path,
                current,
                compiled,
                draft: None,
                error: None,
            },
            error,
        )
    }

    pub fn shortcut(&self, action: &str) -> Option<KeyboardShortcut> {
        self.compiled.get(action).copied()
    }

    pub fn open(&mut self) {
        self.draft = Some(self.current.clone());
        self.error = None;
    }

    pub fn set_binding(&mut self, action: String, chord: String) -> Result<()> {
        let mut draft = self.current.clone();
        draft.bindings.insert(action, chord);
        self.apply(draft)
    }

    fn apply(&mut self, current: Shortcuts) -> Result<()> {
        let compiled = current.compile()?;
        current.write(&self.path)?;
        self.current = current;
        self.compiled = compiled;
        Ok(())
    }

    fn pressed(&self, ctx: &egui::Context, allowed: impl Fn(&str) -> bool) -> Option<String> {
        ctx.input_mut(|input| {
            let (index, action) = input.events.iter().enumerate().find_map(|(index, event)| {
                let egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat: false,
                    ..
                } = event
                else {
                    return None;
                };
                self.compiled.iter().find_map(|(action, shortcut)| {
                    (allowed(action)
                        && *key == shortcut.logical_key
                        && modifiers.matches_exact(shortcut.modifiers))
                    .then_some((index, action))
                })
            })?;
            input.events.remove(index);
            Some(action.clone())
        })
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.draft.take() else {
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("editor-keymap")).show(ctx, |ui| {
            ui.set_width(365.0);
            ui.heading("Keyboard shortcuts");
            ui.label("Use Command, Shift or Alt with a key. Leave blank to unbind.");
            egui::Grid::new("shortcut-rows")
                .striped(true)
                .show(ui, |ui| {
                    for (id, _) in DEFAULTS {
                        ui.label(action_label(id).expect("registered shortcut"));
                        ui.add(
                            egui::TextEdit::singleline(
                                draft.bindings.entry(id.to_owned()).or_default(),
                            )
                            .desired_width(178.0),
                        );
                        ui.end_row();
                    }
                });
            if let Some(error) = &self.error {
                ui.colored_label(ERROR, error);
            }
            ui.horizontal(|ui| {
                if ui.button("Reset defaults").clicked() {
                    draft = Shortcuts::default();
                    self.error = None;
                }
                if ui.button("Apply").clicked() {
                    match self.apply(draft.clone()) {
                        Ok(()) => close = true,
                        Err(error) => self.error = Some(format!("{error:#}")),
                    }
                }
                close |= ui.button("Cancel").clicked();
            });
        });
        if !close && !modal.should_close() {
            self.draft = Some(draft);
        }
    }
}

impl Editor {
    fn shortcuts_blocked(&self, ctx: &egui::Context) -> bool {
        self.palette.is_open()
            || self.keymap.draft.is_some()
            || self.session.has_active_transaction()
            || ctx.text_edit_focused()
            || self.navigation.capturing()
            || ctx.any_popup_open()
            || self.game_input_captured(ctx)
    }

    pub(super) fn handle_shortcut(&mut self, ctx: &egui::Context) {
        if self.shortcuts_blocked(ctx) {
            return;
        }
        if self.handle_entity_clipboard(ctx) {
            return;
        }
        let viewport_focused = self.navigation.focused(ctx);
        let tools_enabled = viewport_focused && self.transform_tools_enabled();
        if let Some(id) = self.keymap.pressed(ctx, |id| match id {
            FRAME_SELECTION => viewport_focused,
            TOOL_SELECT | TOOL_MOVE | TOOL_ROTATE | TOOL_SCALE => tools_enabled,
            _ => true,
        }) {
            if id == RENAME && !self.play.active() && self.entities.rename_focused_row(ctx) {
                ctx.request_repaint();
                return;
            }
            self.invoke_shortcut(&id, ctx);
        }
    }

    pub(super) fn handle_project_settings_shortcut(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.focused)
            && !self.shortcuts_blocked(ctx)
            && let Some(id) = self
                .keymap
                .pressed(ctx, |id| [SAVE, UNDO, REDO].contains(&id))
        {
            self.invoke_shortcut(&id, ctx);
        }
    }

    fn invoke_shortcut(&mut self, id: &str, ctx: &egui::Context) {
        if let Err(error) = self.start_action(id, ctx) {
            self.error = Some(format!("{error:#}"));
        } else {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_duplicate_binding_preserves_existing_choices() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE);
        let mut shortcuts = Shortcuts::default();
        shortcuts.bindings.remove(DUPLICATE);
        shortcuts.write(&path)?;
        let (keymap, error) = Keymap::load(directory.path());
        assert!(error.is_none());
        assert_eq!(keymap.shortcut(DUPLICATE), Some(parse_chord("Command+D")?));

        shortcuts.bindings.insert(RENAME.into(), "Command+D".into());
        shortcuts.write(&path)?;
        let (keymap, error) = Keymap::load(directory.path());
        assert!(error.is_none());
        assert_eq!(keymap.shortcut(DUPLICATE), None);
        assert_eq!(keymap.shortcut(RENAME), Some(parse_chord("Command+D")?));
        Ok(())
    }

    #[test]
    fn standalone_shortcuts_preserve_play_and_custom_bindings() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE);
        let mut shortcuts = Shortcuts::default();
        shortcuts.bindings.remove(RUN_CURRENT_SCENE);
        shortcuts.bindings.remove(RUN_SPECIFIC_SCENE);
        shortcuts.bindings.insert(RENAME.into(), "Shift+F6".into());
        shortcuts.write(&path)?;

        let (keymap, error) = Keymap::load(directory.path());
        assert!(error.is_none());
        assert_eq!(keymap.shortcut(RUN_CURRENT_SCENE), None);
        assert_eq!(keymap.shortcut(RENAME), Some(parse_chord("Shift+F6")?));
        assert_eq!(keymap.shortcut(PLAY_PAUSE), Some(parse_chord("F6")?));
        assert_eq!(keymap.shortcut(PLAY_STOP), Some(parse_chord("Shift+F5")?));
        assert_eq!(
            keymap.shortcut(RUN_SPECIFIC_SCENE),
            Some(parse_chord("Ctrl+Shift+F5")?)
        );
        Ok(())
    }

    #[test]
    fn rejects_conflicts_and_recovers_invalid_preferences() -> Result<()> {
        let mut shortcuts = Shortcuts::default();
        shortcuts.bindings.insert(REDO.into(), "Ctrl+Z".into());
        assert!(shortcuts.compile().is_err());
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE);
        shortcuts.write(&path)?;
        let (keymap, error) = Keymap::load(directory.path());
        assert!(error.is_some());
        assert_eq!(keymap.shortcut(REDO), Some(parse_chord("Command+Shift+Z")?));
        shortcuts.bindings.insert(REDO.into(), "Command+R".into());
        shortcuts.write(&path)?;
        let (keymap, error) = Keymap::load(directory.path());
        assert!(error.is_none());
        assert_eq!(keymap.shortcut(REDO), Some(parse_chord("Command+R")?));
        Ok(())
    }
}
