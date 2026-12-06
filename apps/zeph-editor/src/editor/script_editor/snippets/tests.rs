use std::{fs, path::Path};

use zeph_asset::AssetId;

use super::*;
use crate::editor::{script_editor::tests::project, workspace::EditorApp};

#[test]
fn personal_snippets_store_merges_writes_and_preserves_a_damaged_library() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let store = || Store {
        directory: Some(temp.path().to_owned()),
    };
    let luau = Snippet {
        name: "Relay".into(),
        language: Kind::Luau,
        source: "local café = 2\r\n".into(),
    };
    store().add(luau.clone())?;
    let rust = Snippet {
        language: Kind::Rust,
        ..luau.clone()
    };
    store().add(rust.clone())?;
    assert_eq!(store().load()?, [luau.clone(), rust.clone()]);
    assert!(
        store()
            .add(Snippet {
                name: "relay".into(),
                ..luau.clone()
            })
            .is_err()
    );
    assert_eq!(store().remove(&luau)?, [rust]);
    assert!(store().remove(&luau).is_err());
    let path = temp.path().join("script-snippets.json");
    let damaged = br#"{"version":99,"snippets":[]}"#;
    fs::write(&path, damaged)?;
    assert!(store().add(luau).is_err());
    assert_eq!(fs::read(path)?, damaged);
    Ok(())
}

#[test]
fn personal_snippets_save_source_selection_and_reopen_in_another_project() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let state = temp.path().join("state");
    save_luau_selection(temp.path(), &state)?;
    reopen_luau_selection(temp.path(), &state)
}

fn reopen_luau_selection(root: &Path, state: &Path) -> Result<()> {
    let second = SourcePane::new();
    let mut destination = app(root, "destination", state, "script/receiver", "-- TARGET\n")?;
    second.frame(&mut destination, Vec::new());
    second.select(&destination, "TARGET");
    second.click(&mut destination, "Personal snippets…");
    second.frame(
        &mut destination,
        vec![egui::Event::Text("setup signal".into())],
    );
    assert!(second.visible(&mut destination, "Signal setup").is_some());
    second.click(&mut destination, "Insert snippet");
    second.frame(&mut destination, Vec::new());
    assert_eq!(text(&destination), "-- local café = 2\r\n\n");
    second.frame(
        &mut destination,
        vec![key(egui::Key::Z, egui::Modifiers::COMMAND)],
    );
    assert_eq!(text(&destination), "-- TARGET\n");
    second.frame(
        &mut destination,
        vec![key(
            egui::Key::Z,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        )],
    );
    assert_eq!(text(&destination), "-- local café = 2\r\n\n");
    assert!(destination.editor.script_editor.is_dirty());
    Ok(())
}

fn save_luau_selection(root: &Path, state: &Path) -> Result<()> {
    let source = "-- Étage\r\nlocal café = 2\r\nreturn café\n";
    let view = SourcePane::new();
    let mut origin = app(root, "origin", state, "script/relay", source)?;
    view.frame(&mut origin, Vec::new());
    view.select(&origin, "local café = 2\r\n");
    view.click(&mut origin, "Personal snippets…");
    view.click(&mut origin, "Save selection…");
    view.frame(&mut origin, vec![egui::Event::Text("Signal setup".into())]);
    view.click(&mut origin, "Save snippet");
    assert_eq!(text(&origin), source);
    assert!(!origin.editor.script_editor.is_dirty());
    assert!(!root.join("origin/script-snippets.json").exists());
    assert!(state.join("script-snippets.json").is_file());
    Ok(())
}

#[test]
fn personal_snippets_filter_rust_and_wgsl_and_keep_the_exact_insertion_caret() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let state = temp.path().join("state");
    let store = Store {
        directory: Some(state.clone()),
    };
    for (name, language, source) in [
        ("Rust value", Kind::Rust, "let brightness = 0.5;"),
        ("WGSL value", Kind::Wgsl, "let brightness = 0.5f;"),
    ] {
        store.add(Snippet {
            name: name.into(),
            language,
            source: source.into(),
        })?;
    }
    for (project_name, id, label, hidden, expected) in [
        (
            "rust",
            "plugin/receiver",
            "Rust value",
            "WGSL value",
            "let brightness = 0.5;",
        ),
        (
            "wgsl",
            "shader/receiver",
            "WGSL value",
            "Rust value",
            "let brightness = 0.5f;",
        ),
    ] {
        let view = SourcePane::new();
        let mut app = app(temp.path(), project_name, &state, id, "α{\n\n}\n")?;
        view.frame(&mut app, Vec::new());
        view.caret(&app, 3..3);
        view.click(&mut app, "Personal snippets…");
        assert!(view.visible(&mut app, hidden).is_none());
        assert!(view.visible(&mut app, label).is_some());
        view.click(&mut app, "Insert snippet");
        view.frame(&mut app, Vec::new());
        assert_eq!(text(&app), format!("α{{\n{expected}\n}}\n"));
        let open = &app.editor.script_editor.documents[0];
        let cursor = egui::TextEdit::load_state(&view.ctx, source_id(open, open.revision))
            .and_then(|state| state.cursor.char_range())
            .unwrap();
        assert_eq!(
            cursor.as_sorted_char_range().start.0,
            3 + expected.chars().count()
        );
        assert!(cursor.is_empty());
        view.frame(&mut app, vec![key(egui::Key::Z, egui::Modifiers::COMMAND)]);
        assert_eq!(text(&app), "α{\n\n}\n");
    }
    Ok(())
}

fn app(parent: &Path, name: &str, state: &Path, id: &str, text: &str) -> Result<Box<EditorApp>> {
    let root = parent.join(name);
    fs::create_dir(&root)?;
    let mut app = Box::new(project(&root)?);
    app.editor.set_script_snippet_directory(Some(state));
    let kind = Kind::of(&AssetId::parse(id)?);
    let file = match kind {
        Kind::Rust => "source.rs",
        Kind::Wgsl => "source.wgsl",
        Kind::Luau => "source.luau",
    };
    app.editor.script_editor.documents.push(ScriptDocument {
        id: AssetId::parse(id)?,
        module: None,
        path: root.join(file),
        text: text.into(),
        saved: text.into(),
        save_error: None,
        revision: 1,
        #[cfg(feature = "luau")]
        syntax_error: None,
        #[cfg(feature = "luau")]
        syntax_edited_at: None,
    });
    app.editor.script_editor.activate(Some(0));
    Ok(app)
}

fn text(app: &EditorApp) -> &str {
    &app.editor.script_editor.documents[0].text
}

struct SourcePane {
    ctx: egui::Context,
}

impl SourcePane {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        Self { ctx }
    }

    fn frame(&self, app: &mut EditorApp, events: Vec<egui::Event>) -> egui::FullOutput {
        self.ctx.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1800.0, 720.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.editor.script_editor_panel(ui),
        )
    }

    fn visible(&self, app: &mut EditorApp, target: &str) -> Option<egui::Pos2> {
        self.frame(app, Vec::new())
            .shapes
            .iter()
            .find_map(|clipped| {
                let egui::Shape::Text(text) = &clipped.shape else {
                    return None;
                };
                let pos = text.visual_bounding_rect().center();
                (text.galley.text() == target && clipped.clip_rect.contains(pos)).then_some(pos)
            })
    }

    fn click(&self, app: &mut EditorApp, label: &str) {
        let pos = self
            .visible(app, label)
            .unwrap_or_else(|| panic!("Cannot locate {label}"));
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(app, vec![egui::Event::PointerMoved(pos), button(true)]);
        self.frame(app, vec![button(false)]);
        self.frame(app, Vec::new());
    }

    fn select(&self, app: &EditorApp, needle: &str) {
        let source = text(app);
        let start = source[..source.find(needle).unwrap()].chars().count();
        self.caret(app, start..start + needle.chars().count());
    }

    fn caret(&self, app: &EditorApp, range: Range<usize>) {
        let open = &app.editor.script_editor.documents[0];
        let id = source_id(open, open.revision);
        let mut state = egui::TextEdit::load_state(&self.ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(range.end),
                egui::text::CCursor::new(range.start),
            )));
        state.store(&self.ctx, id);
    }
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}
