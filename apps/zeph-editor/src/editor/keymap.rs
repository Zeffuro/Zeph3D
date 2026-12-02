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
    Editor,
    actions::{
        CLOSE_ACTIVE_SCENE_TAB, CREATE_SCENE, DELETE_ENTITY, DUPLICATE, FIND, FIND_IN_FILES,
        FRAME_SELECTION, NEXT_SCENE_TAB, PLAY_PAUSE, PLAY_START, PLAY_STEP, PLAY_STOP,
        PREVIOUS_SCENE_TAB, REDO, RENAME, RUN_CURRENT_SCENE, RUN_SPECIFIC_SCENE, SAVE, SAVE_COPY,
        SEARCH_EVERYWHERE, TOOL_MOVE, TOOL_ROTATE, TOOL_SCALE, TOOL_SELECT, UNDO, action_label,
    },
};

#[cfg(test)]
mod play_tests;
mod settings;

pub(super) fn consume_plain_key(events: &mut Vec<egui::Event>, key: Key) -> bool {
    let previous = events.len();
    events.retain(|event| {
        !matches!(event, egui::Event::Key { key: pressed_key, pressed: true, modifiers, .. }
            if *pressed_key == key && modifiers.matches_exact(Modifiers::NONE))
    });
    events.len() != previous
}

pub(super) fn consume_plain_enter_press(events: &mut Vec<egui::Event>) -> bool {
    let mut initial_press = false;
    events.retain(|event| match event {
        egui::Event::Key {
            key: Key::Enter,
            pressed: true,
            repeat,
            modifiers,
            ..
        } if modifiers.matches_exact(Modifiers::NONE) => {
            initial_press |= !repeat;
            false
        }
        _ => true,
    });
    initial_press
}

const FILE: &str = ".zeph-editor-keymap.json";
const VERSION: u32 = 1;
const MAX_FILE_BYTES: u64 = 8192;
const REDO_ALTERNATE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::Y);
const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "Search",
        &[
            (FIND, "Command+Shift+A"),
            (SEARCH_EVERYWHERE, "Command+K"),
            (FIND_IN_FILES, "Command+Shift+F"),
        ],
    ),
    (
        "Play",
        &[
            (PLAY_START, "F5"),
            (PLAY_STOP, "Shift+F5"),
            (PLAY_PAUSE, "F6"),
            (PLAY_STEP, "F7"),
            (RUN_CURRENT_SCENE, "Shift+F6"),
            (RUN_SPECIFIC_SCENE, "Ctrl+Shift+F5"),
        ],
    ),
    (
        "Editing",
        &[
            (UNDO, "Command+Z"),
            (REDO, "Command+Shift+Z"),
            (RENAME, "F2"),
            (DELETE_ENTITY, "Delete"),
            (DUPLICATE, "Command+D"),
        ],
    ),
    (
        "Scenes",
        &[
            (SAVE, "Command+S"),
            (SAVE_COPY, "Command+Shift+S"),
            (CREATE_SCENE, "Command+N"),
            (NEXT_SCENE_TAB, "Ctrl+Tab"),
            (PREVIOUS_SCENE_TAB, "Ctrl+Shift+Tab"),
            (CLOSE_ACTIVE_SCENE_TAB, "Command+Shift+W"),
        ],
    ),
    (
        "Viewport",
        &[
            (FRAME_SELECTION, "F"),
            (TOOL_SELECT, "Q"),
            (TOOL_MOVE, "W"),
            (TOOL_ROTATE, "E"),
            (TOOL_SCALE, "R"),
        ],
    ),
];

fn defaults() -> impl Iterator<Item = (&'static str, &'static str)> {
    GROUPS
        .iter()
        .flat_map(|(_, bindings)| bindings.iter().copied())
}

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct Shortcuts {
    version: u32,
    bindings: BTreeMap<String, String>,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            version: VERSION,
            bindings: defaults()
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
    query: String,
    error: Option<String>,
}

impl Keymap {
    pub fn load(root: &Path) -> (Self, Option<anyhow::Error>) {
        let path = root.join(FILE);
        let loaded = Shortcuts::read(&path).and_then(|mut current| {
            let mut compiled = current.compile()?;
            for (action, chord) in defaults() {
                if matches!(
                    action,
                    DUPLICATE
                        | DELETE_ENTITY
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
                        | SEARCH_EVERYWHERE
                        | FIND_IN_FILES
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
                query: String::new(),
                error: None,
            },
            error,
        )
    }

    pub fn shortcut(&self, action: &str) -> Option<KeyboardShortcut> {
        self.compiled.get(action).copied()
    }

    pub(super) fn uses_shortcut(&self, key: Key, modifiers: Modifiers) -> bool {
        self.compiled.values().any(|shortcut| {
            shortcut.logical_key == key && modifiers.matches_exact(shortcut.modifiers)
        })
    }

    pub fn redo_alternate(&self) -> Option<KeyboardShortcut> {
        self.shortcut(REDO)?;
        let ctrl = if cfg!(target_os = "macos") {
            Modifiers::CTRL
        } else {
            Modifiers::CTRL | Modifiers::COMMAND
        };
        (!self.compiled.values().any(|shortcut| {
            shortcut.logical_key == REDO_ALTERNATE.logical_key
                && ctrl.matches_exact(shortcut.modifiers)
        }))
        .then_some(REDO_ALTERNATE)
    }

    pub fn discard_draft(&mut self) {
        self.draft = None;
        self.query.clear();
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

    fn pressed(
        &self,
        ctx: &egui::Context,
        allowed: impl Fn(&str, Key, Modifiers, &[egui::Event]) -> bool,
    ) -> Option<String> {
        ctx.input_mut(|input| {
            let (index, action, _) = self.pressed_at(&input.events, allowed)?;
            input.events.remove(index);
            Some(action.to_owned())
        })
    }

    fn pressed_at(
        &self,
        events: &[egui::Event],
        allowed: impl Fn(&str, Key, Modifiers, &[egui::Event]) -> bool,
    ) -> Option<(usize, &str, Modifiers)> {
        events.iter().enumerate().find_map(|(index, event)| {
            let egui::Event::Key {
                key,
                physical_key,
                modifiers,
                pressed: true,
                repeat: false,
                ..
            } = event
            else {
                return None;
            };
            let matches = |shortcut: &KeyboardShortcut| {
                *key == shortcut.logical_key && modifiers.matches_exact(shortcut.modifiers)
            };
            let action = self
                .compiled
                .iter()
                .find(|(_, shortcut)| matches(shortcut))
                .map(|(action, _)| action.as_str())
                .or_else(|| {
                    (matches(&REDO_ALTERNATE) && self.redo_alternate().is_some()).then_some(REDO)
                })?;
            allowed(
                action,
                physical_key.unwrap_or(*key),
                *modifiers,
                &events[..index],
            )
            .then_some((index, action, *modifiers))
        })
    }
}

impl Editor {
    pub(super) fn handle_search_shortcut(&mut self, ctx: &egui::Context) {
        if self.scene_navigation_enabled()
            && !self.palette.is_open()
            && !self.navigation.capturing()
            && !self.terrain_tools.capturing()
            && !ctx.any_popup_open()
            && ctx.input(|input| input.focused)
            && let Some(id) = self.keymap.pressed(ctx, |id, _, _, _| {
                matches!(id, SEARCH_EVERYWHERE | FIND_IN_FILES)
            })
        {
            self.invoke_shortcut(&id, ctx);
        }
    }

    fn shortcuts_blocked(&self, ctx: &egui::Context) -> bool {
        self.palette.is_open()
            || self.session.has_active_transaction()
            || self.terrain_tools.capturing()
            || ctx.text_edit_focused()
            || self.navigation.capturing()
            || ctx.any_popup_open()
            || !ctx.input(super::input::window_focused)
    }

    pub(super) fn handle_play_shortcut_before_input(&mut self, ctx: &egui::Context) -> bool {
        if self.shortcuts_blocked(ctx)
            || self.input_binding.is_some()
            || ctx.memory(|memory| memory.top_modal_layer().is_some())
        {
            return false;
        }
        let mut stepped = false;
        loop {
            let paused = self.play.mode() == super::play::Mode::Paused;
            let Some(session) = self.play.session.as_mut() else {
                return stepped;
            };
            if session.editing_play_input() {
                return stepped;
            }
            let Some(input) = &mut session.input else {
                return stepped;
            };
            let sample_prefix = paused && input.can_sample_step_prefix(ctx);
            let action = ctx.input_mut(|state| {
                let (index, id, modifiers) =
                    self.keymap.pressed_at(&state.events, |id, physical_key, modifiers, earlier| {
                        (matches!(id, PLAY_STOP | PLAY_PAUSE) || (id == PLAY_STEP && paused))
                            && !input.claims_key(physical_key, modifiers)
                            // A pointer can change the input owner before the game samples this key.
                            && !earlier.iter().any(|event| matches!(event,
                                egui::Event::PointerButton { .. }
                                    | egui::Event::Touch { phase: egui::TouchPhase::Start | egui::TouchPhase::End, .. }
                            ))
                    })?;
                let sample_prefix = id == PLAY_STEP && sample_prefix;
                if stepped && !sample_prefix {
                    return None;
                }
                state.events.remove(index);
                Some((id.to_owned(), sample_prefix.then_some((index, modifiers))))
            });
            let Some((id, prefix)) = action else {
                return stepped;
            };
            if let Some((end, modifiers)) = prefix
                && let Err(error) = input.sample_step_prefix(ctx, end, modifiers)
            {
                self.report_action_error(format!("Game view: {error:#}"));
                return true;
            }
            self.invoke_shortcut(&id, ctx);
            if prefix.is_none() {
                return true;
            }
            stepped = true;
        }
    }

    pub(super) fn handle_shortcut(&mut self, ctx: &egui::Context) {
        if self.shortcuts_blocked(ctx) || self.game_input_captured(ctx) {
            return;
        }
        if self.handle_entity_clipboard(ctx) {
            return;
        }
        let viewport_focused = self.navigation.focused(ctx);
        let tools_enabled = viewport_focused && self.transform_tools_enabled();
        let entity_focused = self.entities.hierarchy_focused(ctx)
            || (viewport_focused && self.runtime_ui_preview().is_none());
        let can_delete = entity_focused
            && ctx.input(|input| input.focused)
            && !self.play.active()
            && !self.showing_recipe_preview()
            && self.entities.selected().is_some();
        if let Some(id) = self.keymap.pressed(ctx, |id, _, _, _| match id {
            SEARCH_EVERYWHERE | FIND_IN_FILES => false,
            FRAME_SELECTION => viewport_focused,
            TOOL_SELECT | TOOL_MOVE | TOOL_ROTATE | TOOL_SCALE => tools_enabled,
            DELETE_ENTITY => can_delete,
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
        if !self.shortcuts_blocked(ctx)
            && !self.game_input_captured(ctx)
            && let Some(id) = self
                .keymap
                .pressed(ctx, |id, _, _, _| [SAVE, UNDO, REDO].contains(&id))
        {
            self.invoke_shortcut(&id, ctx);
        }
    }

    fn invoke_shortcut(&mut self, id: &str, ctx: &egui::Context) {
        if let Err(error) = self.start_action(id, ctx) {
            self.report_action_error(format!("{error:#}"));
        } else {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{play, scene_entities};
    use zeph_render::editing::EditSession;

    #[test]
    fn focused_delete_keeps_play_and_text_input_safe_and_undoes_one_edit() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let manifest = br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "geometry":{"type":"entities","entities":[{"id":"cube","name":"Cube"}]}}]
        }"#;
        let mut editor = Editor::from_session(
            EditSession::read_manifest(&manifest[..])?,
            directory.path(),
            None,
        );
        let scene = scene_entities(&editor.session, "workshop").unwrap();
        editor
            .entities
            .select_entity("workshop", scene, Some("cube"), false);
        let original = editor.session.manifest_json()?;
        let context = egui::Context::default();
        let delete = || egui::RawInput {
            events: [true, false]
                .map(|pressed| egui::Event::Key {
                    key: Key::Delete,
                    physical_key: Some(Key::Delete),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .to_vec(),
            ..Default::default()
        };
        let viewport = |ui: &mut egui::Ui, editor: &mut Editor, focus: bool| {
            let response = ui.allocate_response(egui::vec2(80.0, 50.0), egui::Sense::click());
            if focus {
                response.request_focus();
            }
            editor.interact_navigation(ui, &response).unwrap();
        };
        let text_id = egui::Id::new("delete-test-text");
        let mut value = String::new();
        let _ = context.run_ui(Default::default(), |ui| {
            viewport(ui, &mut editor, true);
            ui.add(egui::TextEdit::singleline(&mut value).id(text_id))
                .request_focus();
        });
        let _ = context.run_ui(delete(), |ui| {
            viewport(ui, &mut editor, false);
            ui.add(egui::TextEdit::singleline(&mut value).id(text_id));
            editor.handle_shortcut(ui.ctx());
        });
        assert_eq!(editor.session.manifest_json()?, original);

        editor.change_play(play::Command::Start)?;
        let _ = context.run_ui(delete(), |ui| {
            viewport(ui, &mut editor, true);
            editor.handle_shortcut(ui.ctx());
        });
        assert_eq!(editor.session.manifest_json()?, original);
        assert!(editor.error.is_none());
        editor.change_play(play::Command::Stop)?;

        let _ = context.run_ui(delete(), |ui| {
            viewport(ui, &mut editor, true);
            editor.handle_shortcut(ui.ctx());
        });
        assert!(
            scene_entities(&editor.session, "workshop")
                .unwrap()
                .entities
                .is_empty()
        );
        editor.invoke_action(UNDO, None)?;
        assert_eq!(editor.session.manifest_json()?, original);
        assert!(!editor.session.can_undo());
        Ok(())
    }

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

    #[test]
    fn redo_accepts_both_default_chords_and_respects_custom_bindings() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let (mut keymap, error) = Keymap::load(directory.path());
        assert!(error.is_none());
        let context = egui::Context::default();
        let press = |keymap: &Keymap, shortcut: KeyboardShortcut| {
            let mut action = None;
            let _ = context.run_ui(
                egui::RawInput {
                    events: [true, false]
                        .map(|pressed| egui::Event::Key {
                            key: shortcut.logical_key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: shortcut.modifiers,
                        })
                        .to_vec(),
                    ..Default::default()
                },
                |ui| action = keymap.pressed(ui.ctx(), |_, _, _, _| true),
            );
            action
        };
        let primary = parse_chord("Command+Shift+Z")?;
        let alternate = KeyboardShortcut::new(Modifiers::CTRL | Modifiers::COMMAND, Key::Y);
        assert_eq!(press(&keymap, primary).as_deref(), Some(REDO));
        assert_eq!(press(&keymap, alternate).as_deref(), Some(REDO));
        keymap.set_binding(RENAME.into(), "Command+Y".into())?;
        assert_eq!(press(&keymap, alternate).as_deref(), Some(RENAME));
        assert_eq!(press(&keymap, primary).as_deref(), Some(REDO));
        keymap.set_binding(RENAME.into(), "F2".into())?;
        keymap.set_binding(REDO.into(), String::new())?;
        assert_eq!(press(&keymap, alternate), None);
        Ok(())
    }
}
