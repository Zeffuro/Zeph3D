#[cfg(feature = "luau")]
use std::time::Instant;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use anyhow::{Result, bail, ensure};
use eframe::egui;
use zeph_asset::AssetId;

use super::{Editor, assets::AssetBrowser, document::SaveOutcome};

#[cfg(any(feature = "luau", feature = "wasm"))]
mod insertion;
#[cfg(all(test, feature = "wasm"))]
pub(super) use insertion::rust_property_reader;
mod definition;
mod files;
pub(super) use files::Kind as SourceKind;
mod language;
#[cfg(feature = "wasm")]
mod module_creation;
mod reference;
mod rename;
mod snippets;
mod source_import;
mod toolbar;
mod workspace;
use zeph_render::editing::EditSession;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct ScriptEditor {
    documents: Vec<ScriptDocument>,
    active: Option<usize>,
    filter: String,
    request_focus: bool,
    focus_source: bool,
    hide_sidebar: bool,
    show_outline: bool,
    reference: Option<reference::Reference>,
    rename: rename::Rename,
    snippets: snippets::PersonalSnippets,
    pending: Option<(usize, FileAction)>,
    files: files::Catalog,
    language: language::Language,
    rust_language: language::Language,
    shader_language: language::Language,
    shader_changed: bool,
    luau_overlays_changed: bool,
    rust_overlays_changed: bool,
    error: Option<String>,
    #[cfg(feature = "wasm")]
    new_module: Option<module_creation::Dialog>,
    #[cfg(feature = "wasm")]
    rust_imports: std::collections::VecDeque<source_import::Dialog>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    insertion: Option<insertion::Dialog>,
}

#[derive(Clone, Copy)]
enum FileAction {
    Close,
    Reload,
}

static NEXT_BUFFER: AtomicU64 = AtomicU64::new(1);
const DIAGNOSTIC_IDLE: Duration =
    Duration::from_millis(super::preferences::DEFAULT_SCRIPT_DIAGNOSTIC_DELAY_MS as u64);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ScriptFile {
    pub(super) id: AssetId,
    pub(super) module: Option<PathBuf>,
}

impl From<AssetId> for ScriptFile {
    fn from(id: AssetId) -> Self {
        Self { id, module: None }
    }
}

struct ScriptDocument {
    id: AssetId,
    module: Option<PathBuf>,
    path: PathBuf,
    text: String,
    saved: String,
    save_error: Option<String>,
    revision: u64,
    #[cfg(feature = "luau")]
    syntax_error: Option<String>,
    #[cfg(feature = "luau")]
    syntax_edited_at: Option<Instant>,
}

impl ScriptDocument {
    fn read(
        assets: &AssetBrowser,
        id: &AssetId,
        _module: Option<&Path>,
    ) -> Result<(PathBuf, String)> {
        #[cfg(feature = "wasm")]
        if let Some(module) = _module {
            return assets.read_rust_module(id, module);
        }
        assets.read_script(id)
    }

    fn load(assets: &AssetBrowser, id: AssetId, module: Option<PathBuf>) -> Result<Self> {
        let (path, text) = Self::read(assets, &id, module.as_deref())?;
        #[cfg(feature = "luau")]
        let syntax_error = if id.as_str().starts_with("script/") {
            Self::syntax_error(&text)
        } else {
            None
        };
        Ok(Self {
            id,
            module,
            path,
            #[cfg(feature = "luau")]
            syntax_error,
            #[cfg(feature = "luau")]
            syntax_edited_at: None,
            saved: text.clone(),
            save_error: None,
            text,
            revision: NEXT_BUFFER.fetch_add(1, Ordering::Relaxed),
        })
    }

    #[cfg(feature = "luau")]
    fn syntax_error(text: &str) -> Option<String> {
        if text.len() > zeph_asset::MAX_SCRIPT_SOURCE_BYTES {
            return None;
        }
        zeph_luau::authoring::check_syntax(text)
            .err()
            .map(|error| error.to_string())
    }

    #[cfg(feature = "luau")]
    fn defer_syntax(&mut self, now: Instant) {
        self.syntax_error = None;
        self.syntax_edited_at = Some(now);
    }

    #[cfg(feature = "luau")]
    fn poll_syntax(&mut self, now: Instant, diagnostic_idle: Duration) -> Option<Duration> {
        let due = self.syntax_edited_at? + diagnostic_idle;
        if now < due {
            return Some(due - now);
        }
        self.syntax_edited_at = None;
        self.syntax_error = Self::syntax_error(&self.text);
        None
    }

    fn is_dirty(&self) -> bool {
        self.text != self.saved
    }

    fn replace_text(&mut self, text: String, revision: Option<u64>) {
        self.text = text;
        self.save_error = None;
        self.revision = revision.unwrap_or_else(|| NEXT_BUFFER.fetch_add(1, Ordering::Relaxed));
        #[cfg(feature = "luau")]
        if self.is_luau() {
            self.defer_syntax(Instant::now());
        }
    }

    fn is_luau(&self) -> bool {
        files::Kind::of(&self.id) == files::Kind::Luau
    }

    fn rust_crate_dir(&self) -> Option<&Path> {
        (files::Kind::of(&self.id) == files::Kind::Rust)
            .then(|| {
                self.module
                    .as_deref()
                    .map_or(1, |path| path.components().count())
            })
            .and_then(|depth| self.path.ancestors().nth(depth + 1))
    }

    fn title(&self) -> String {
        self.module.as_deref().map_or_else(
            || self.id.as_str().to_owned(),
            |module| files::project_path(module, None),
        )
    }

    fn save(&mut self, assets: &mut AssetBrowser, session: &mut EditSession) -> Result<()> {
        if self.is_dirty() {
            match self.module.as_deref() {
                None if files::Kind::of(&self.id) == files::Kind::Wgsl => {
                    assets.save_shader(session, &self.id, &self.path, &self.saved, &self.text)?;
                }
                #[cfg(feature = "wasm")]
                Some(module) => {
                    assets.save_rust_module(
                        &self.id,
                        module,
                        &self.path,
                        &self.saved,
                        &self.text,
                    )?;
                }
                _ => assets.save_script(&self.id, &self.path, &self.saved, &self.text)?,
            }
            self.saved.clone_from(&self.text);
        }
        Ok(())
    }
}

impl ScriptEditor {
    pub(super) fn open(&mut self, assets: &AssetBrowser, id: AssetId) -> Result<()> {
        self.open_file(assets, id)?;
        self.request_focus = true;
        self.focus_source = true;
        Ok(())
    }

    pub(super) fn reveal_created_file(&mut self) {
        self.hide_sidebar = false;
        self.show_outline = false;
        self.filter.clear();
    }

    pub(super) fn open_search_hit(
        &mut self,
        assets: &AssetBrowser,
        file: ScriptFile,
        line: Option<usize>,
    ) -> Result<()> {
        self.open_source(assets, file.id, file.module)?;
        self.request_focus = true;
        self.focus_source = true;
        if let Some(line) = line {
            let open = &self.documents[self.active.expect("opened script is active")];
            ensure!(
                if open.is_luau() {
                    self.language.jump_to_line(open, line)
                } else if files::Kind::of(&open.id) == files::Kind::Wgsl {
                    self.shader_language.jump_to_line(open, line)
                } else {
                    self.rust_language.jump_to_line(open, line)
                },
                "Script changed. Line {line} is unavailable."
            );
        }
        Ok(())
    }

    #[cfg(feature = "wasm")]
    pub(super) fn open_rust_diagnostic(
        &mut self,
        assets: &AssetBrowser,
        id: AssetId,
        diagnostic: &super::project_rust::Diagnostic,
    ) -> Result<()> {
        let module =
            (diagnostic.relative != Path::new("lib.rs")).then(|| diagnostic.relative.clone());
        let disk = ScriptDocument::load(assets, id, module)?;
        let index = self
            .documents
            .iter()
            .position(|open| open.id == disk.id && open.module == disk.module);
        ensure!(
            blake3::hash(disk.text.as_bytes()) == diagnostic.source_hash
                && disk.text.is_char_boundary(diagnostic.byte)
                && index.is_none_or(|index| {
                    let open = &self.documents[index];
                    open.path == disk.path && open.text == disk.text
                }),
            "Source changed since this build. Build again for an updated location."
        );
        let index = index.unwrap_or_else(|| {
            self.documents.push(disk);
            self.documents.len() - 1
        });
        self.activate(Some(index));
        self.request_focus = true;
        self.focus_source = true;
        self.rust_language
            .jump_to_byte(&self.documents[index], diagnostic.byte);
        Ok(())
    }

    fn open_file(&mut self, assets: &AssetBrowser, id: AssetId) -> Result<()> {
        self.open_source(assets, id, None)
    }

    fn open_source(
        &mut self,
        assets: &AssetBrowser,
        id: AssetId,
        module: Option<PathBuf>,
    ) -> Result<()> {
        let index = if let Some(index) = self
            .documents
            .iter()
            .position(|open| open.id == id && open.module == module)
        {
            index
        } else {
            let index = self.documents.len();
            self.documents
                .push(ScriptDocument::load(assets, id, module)?);
            index
        };
        self.activate(Some(index));
        Ok(())
    }

    fn activate(&mut self, index: Option<usize>) {
        if self.active != index {
            self.active = index;
            self.error = None;
            self.focus_source = index.is_some();
            self.language.invalidate(true);
            self.rust_language.invalidate(true);
            self.invalidate_source_overlays();
        }
    }

    fn invalidate_source_overlays(&mut self) {
        self.luau_overlays_changed = true;
        self.rust_overlays_changed = true;
    }

    pub(super) fn take_focus_request(&mut self) -> bool {
        std::mem::take(&mut self.request_focus)
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.documents.iter().any(ScriptDocument::is_dirty)
    }

    pub(super) fn dirty_game_script(&self) -> Option<&AssetId> {
        self.documents
            .iter()
            .find(|doc| doc.is_dirty() && files::Kind::of(&doc.id) != files::Kind::Wgsl)
            .map(|doc| &doc.id)
    }

    fn save(
        &mut self,
        assets: &mut AssetBrowser,
        session: &mut EditSession,
        index: usize,
    ) -> Result<SaveOutcome> {
        let doc = &mut self.documents[index];
        if !doc.is_dirty() {
            return Ok(SaveOutcome::Unchanged);
        }
        let shader_changed = files::Kind::of(&doc.id) == files::Kind::Wgsl;
        if let Err(error) = doc.save(assets, session) {
            #[cfg(windows)]
            let error = {
                use windows_sys::Win32::Foundation::{
                    ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
                };
                let code = error
                    .downcast_ref::<std::io::Error>()
                    .and_then(std::io::Error::raw_os_error)
                    .map(|code| code as u32);
                if matches!(code, Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)) {
                    error.context("Close the app locking the file, then save again")
                } else {
                    error
                }
            };
            doc.save_error = Some(format!("{error:#}"));
            return Err(error);
        }
        doc.save_error = None;
        self.shader_changed |= shader_changed;
        self.invalidate_source_overlays();
        self.error = None;
        Ok(SaveOutcome::Saved)
    }

    #[cfg(feature = "wasm")]
    pub(super) fn save_crate(
        &mut self,
        assets: &mut AssetBrowser,
        session: &mut EditSession,
        id: &AssetId,
    ) -> Result<()> {
        for index in 0..self.documents.len() {
            if self.documents[index].id == *id {
                self.save(assets, session, index)?;
            }
        }
        Ok(())
    }

    fn save_all(
        &mut self,
        assets: &mut AssetBrowser,
        session: &mut EditSession,
    ) -> Result<SaveOutcome> {
        let mut outcome = SaveOutcome::Unchanged;
        let mut errors = Vec::new();
        for index in 0..self.documents.len() {
            match self.save(assets, session, index) {
                Ok(SaveOutcome::Unchanged) => {}
                Ok(SaveOutcome::Saved) => outcome = SaveOutcome::Saved,
                Err(error) => errors.push(format!("{}: {error:#}", self.documents[index].title())),
            }
        }
        if !errors.is_empty() {
            bail!("{}", errors.join("\n"));
        }
        Ok(outcome)
    }

    fn apply_file_action(
        &mut self,
        assets: &AssetBrowser,
        session: &mut EditSession,
        index: usize,
        action: FileAction,
    ) -> Result<()> {
        let document = &self.documents[index];
        let discard_rust = document
            .rust_crate_dir()
            .filter(|_| document.is_dirty())
            .map(Path::to_owned);
        match action {
            FileAction::Reload => {
                let document = &self.documents[index];
                let mut fresh =
                    ScriptDocument::load(assets, document.id.clone(), document.module.clone())?;
                if files::Kind::of(&document.id) == files::Kind::Wgsl {
                    match session.load_project_shader(assets.source_project_root(), &document.id) {
                        Ok(()) => self.shader_changed = true,
                        Err(error) => fresh.save_error = Some(format!("{error:#}")),
                    }
                }
                self.documents[index] = fresh;
                if self.active == Some(index) {
                    self.focus_source = true;
                    self.language.invalidate(true);
                    self.rust_language.invalidate(true);
                }
            }
            FileAction::Close => {
                self.documents.remove(index);
                match self.active {
                    Some(active) if active == index => {
                        self.active = None;
                        if self.documents.is_empty() {
                            self.focus_source = false;
                            self.language.invalidate(true);
                            self.rust_language.invalidate(true);
                        } else {
                            self.activate(Some(index.min(self.documents.len() - 1)));
                        }
                    }
                    Some(active) if active > index => self.active = Some(active - 1),
                    _ => {}
                }
            }
        }
        if let Some(root) = discard_rust {
            self.rust_language.discard_rust_overlay(&root);
        }
        self.invalidate_source_overlays();
        self.error = None;
        Ok(())
    }

    fn request_file_action(
        &mut self,
        assets: &AssetBrowser,
        session: &mut EditSession,
        index: usize,
        action: FileAction,
    ) {
        if self.documents[index].is_dirty() {
            self.pending = Some((index, action));
        } else if let Err(error) = self.apply_file_action(assets, session, index, action) {
            self.error = Some(format!("Script file: {error:#}"));
        }
    }
}

impl Editor {
    pub(super) fn script_editor_panel(&mut self, ui: &mut egui::Ui) {
        self.script_file_drop(ui);
        let preferences = self.extensions.current();
        for language in [
            &mut self.script_editor.language,
            &mut self.script_editor.rust_language,
            &mut self.script_editor.shader_language,
        ] {
            language.set_diagnostic_idle(Duration::from_millis(
                preferences.script_diagnostic_delay_ms.into(),
            ));
            language.bracket_colors = Some(preferences.script_bracket_colors);
        }
        self.show_script_toolbar(ui);
        if self.play.has_script_faults() {
            ui.horizontal_wrapped(|ui| {
                self.play_script_errors(ui);
                self.script_restart_button(ui);
            });
        }
        ui.separator();
        let root = self
            .document
            .as_ref()
            .map(super::Document::project_root_identity);
        let footer = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let pane = egui::Rect::from_min_size(
            ui.next_widget_position(),
            egui::vec2(
                ui.available_width(),
                (ui.available_height() - footer).max(0.0),
            ),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
            self.script_editor.show(
                ui,
                &mut self.assets,
                root,
                &mut self.session,
                &self.selected,
            );
        });
        if let Some(index) = self.script_editor.active {
            let document = &self.script_editor.documents[index];
            let path = files::project_path(&document.path, root);
            if cfg!(feature = "wasm") && files::Kind::of(&document.id) == files::Kind::Rust {
                #[cfg(feature = "wasm")]
                self.rust_build_status(ui, &document.id.clone(), &path);
            } else {
                ui.add(egui::Label::new(egui::RichText::new(&path).weak()).truncate())
                    .on_hover_text(path);
            }
        }
        #[cfg(feature = "wasm")]
        self.show_new_rust_module(ui.ctx());
        #[cfg(feature = "wasm")]
        self.show_rust_file_import(ui.ctx());
        self.preview_pending |= std::mem::take(&mut self.script_editor.shader_changed);
    }

    pub(super) fn save_script_edits(&mut self) -> Result<SaveOutcome> {
        let result = self
            .script_editor
            .save_all(&mut self.assets, &mut self.session);
        self.preview_pending |= std::mem::take(&mut self.script_editor.shader_changed);
        result
    }
}
