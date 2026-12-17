use std::{fs, path::Path};

use super::*;
#[cfg(feature = "wasm")]
mod compiler_navigation;
#[cfg(feature = "luau")]
mod play_recovery;
mod save_failures;
use crate::editor::{
    Document,
    entities::InspectorEdit,
    workspace::{EditorApp, documents::Unsaved},
};

const MANIFEST: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"main",
    "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}]
}"#;

#[cfg(feature = "wasm")]
#[test]
fn rust_module_buffers_keep_identity_and_check_external_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let src = root.path().join("source/rust/motion/src");
    let sibling = PathBuf::from("parts/helper.rs");
    fs::create_dir_all(src.join("parts"))?;
    fs::write(src.join("lib.rs"), "mod parts;")?;
    fs::write(src.join(&sibling), "pub fn helper() {}")?;
    let mut app = project(root.path())?;
    let assets = &mut app.editor.assets;
    let mut dock = ScriptEditor::default();
    let asset = AssetId::parse("plugin/motion")?;
    dock.open_file(assets, asset.clone())?;
    dock.open_source(assets, asset.clone(), Some(sibling.clone()))?;
    let module = dock.active.unwrap();
    assert_eq!(
        dock.documents[module].rust_crate_dir(),
        dock.documents[0].rust_crate_dir()
    );
    dock.documents[0].text.push_str("\nfn entry() {}");
    dock.documents[module].text.push_str("\npub fn draft() {}");
    dock.open_file(assets, asset.clone())?;
    dock.open_source(assets, asset.clone(), Some(sibling.clone()))?;
    assert_eq!(dock.documents.len(), 2);
    assert_eq!(dock.active, Some(module));
    assert!(dock.documents[module].is_dirty());
    assert_eq!(dock.dirty_game_script(), Some(&asset));

    fs::write(src.join(&sibling), "pub fn external() {}")?;
    assert!(
        dock.save(assets, &mut app.editor.session, module)
            .unwrap_err()
            .to_string()
            .contains("changed on disk")
    );
    assert!(dock.documents[module].text.contains("draft"));
    dock.apply_file_action(assets, &mut app.editor.session, module, FileAction::Reload)?;
    assert_eq!(dock.documents[module].text, "pub fn external() {}");
    dock.documents[module]
        .text
        .push_str("\npub fn accepted() {}");
    dock.save_crate(assets, &mut app.editor.session, &asset)?;
    assert!(!dock.is_dirty());
    assert!(fs::read_to_string(src.join("lib.rs"))?.contains("entry"));
    assert!(fs::read_to_string(src.join(sibling))?.contains("accepted"));
    Ok(())
}

#[cfg(feature = "luau")]
#[test]
fn luau_syntax_feedback_uses_the_local_compiler_without_running_code() {
    let error = ScriptDocument::syntax_error("return function(").unwrap();
    assert!(error.contains("Line 1") || error.contains(":1:"), "{error}");
    assert!(ScriptDocument::syntax_error("error('must not execute')").is_none());
}

#[cfg(feature = "luau")]
#[test]
fn luau_syntax_checks_wait_for_a_pause_per_buffer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    let first_path = scripts.join("first.luau");
    fs::write(&first_path, "return function(")?;
    fs::write(scripts.join("second.luau"), "return 1")?;
    let mut app = project(root.path())?;
    let assets = &app.editor.assets;
    let first = AssetId::parse("script/first")?;
    let second = AssetId::parse("script/second")?;
    let mut editor = ScriptEditor::default();
    editor.open(assets, first.clone())?;
    let start = Instant::now();

    let first_buffer = &mut editor.documents[0];
    assert!(first_buffer.syntax_error.is_some());
    first_buffer.text = "return".into();
    first_buffer.defer_syntax(start);
    assert!(first_buffer.syntax_error.is_none());
    assert_eq!(
        first_buffer.poll_syntax(start + Duration::from_millis(100), DIAGNOSTIC_IDLE),
        Some(DIAGNOSTIC_IDLE - Duration::from_millis(100))
    );
    first_buffer.text = "return function(".into();
    first_buffer.defer_syntax(start + Duration::from_millis(250));

    editor.open(assets, second)?;
    assert!(editor.documents[1].syntax_error.is_none());
    assert_eq!(editor.documents[1].syntax_edited_at, None);
    editor.open(assets, first)?;
    let first_buffer = &mut editor.documents[editor.active.unwrap()];
    assert_eq!(
        first_buffer.poll_syntax(start + Duration::from_millis(300), DIAGNOSTIC_IDLE),
        Some(DIAGNOSTIC_IDLE - Duration::from_millis(50))
    );
    assert!(first_buffer.syntax_error.is_none());
    assert_eq!(
        first_buffer.poll_syntax(
            start + Duration::from_millis(250) + DIAGNOSTIC_IDLE,
            DIAGNOSTIC_IDLE
        ),
        None
    );
    assert!(first_buffer.syntax_error.is_some());

    first_buffer.text = "return 2".into();
    first_buffer.defer_syntax(start + Duration::from_millis(600));
    assert!(first_buffer.syntax_error.is_none());
    assert_eq!(
        first_buffer.poll_syntax(
            start + Duration::from_millis(600) + DIAGNOSTIC_IDLE,
            DIAGNOSTIC_IDLE
        ),
        None
    );
    assert!(first_buffer.syntax_error.is_none());
    assert_eq!(first_buffer.syntax_edited_at, None);

    first_buffer.defer_syntax(start + Duration::from_millis(1000));
    editor.apply_file_action(assets, &mut app.editor.session, 0, FileAction::Reload)?;
    assert!(editor.documents[0].syntax_error.is_some());
    assert_eq!(editor.documents[0].syntax_edited_at, None);
    Ok(())
}

pub(super) fn project(root: &Path) -> Result<EditorApp> {
    fs::write(root.join("project.json"), MANIFEST)?;
    let (document, session) = Document::load(root)?;
    let mut editor = Editor::from_session(session, root, None);
    editor.document = Some(document);
    Ok(EditorApp::from_editor(editor, root, None))
}

#[test]
fn script_search_navigation_preserves_the_dirty_buffer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = project(root.path())?;
    let id = app.editor.assets.create_script("test")?;
    let assets = &mut app.editor.assets;
    let editor = &mut app.editor.script_editor;
    editor.open(assets, id.clone())?;
    editor.documents[0].text = "-- Étage\r\n-- second line".into();
    editor.open_search_hit(assets, id.clone().into(), Some(2))?;
    let open = &editor.documents[0];
    let source = egui::Id::new(("luau-source", &open.path, open.revision));
    let ctx = egui::Context::default();
    let _ = ctx.run_ui(Default::default(), |ui| {
        editor.show(
            ui,
            assets,
            Some(root.path()),
            &mut app.editor.session,
            "main",
        );
    });
    let cursor = egui::TextEdit::load_state(&ctx, source)
        .and_then(|state| state.cursor.char_range())
        .expect("script search sets the source cursor");
    assert_eq!(cursor.primary.index.0, "-- Étage\r\n".chars().count());
    assert!(editor.open_search_hit(assets, id.into(), Some(99)).is_err());
    assert_eq!(editor.documents[0].text, "-- Étage\r\n-- second line");
    assert!(editor.documents[0].is_dirty());
    Ok(())
}

#[test]
fn script_outline_jumps_through_unsaved_functions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let sources = [
        (
            "script/pilot",
            "assets/script/pilot.luau",
            "-- Étage 😀\r\n",
            "local function",
        ),
        #[cfg(feature = "wasm")]
        (
            "plugin/runner",
            "source/rust/runner/src/lib.rs",
            "// Étage 😀\r\n",
            "fn",
        ),
    ];
    for (_, relative, prefix, _) in sources {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, prefix)?;
    }
    let mut app = project(root.path())?;
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    for (asset, relative, prefix, declaration) in sources {
        let ctx = egui::Context::default();
        let editor = &mut app.editor.script_editor;
        editor.open(&app.editor.assets, AssetId::parse(asset)?)?;
        let open = &editor.documents[editor.active.unwrap()];
        let source_id = egui::Id::new(("luau-source", &open.path, open.revision));
        let frame = |app: &mut EditorApp, events| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(920.0, 500.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| app.editor.script_editor_panel(ui));
                },
            );
        };
        frame(&mut app, vec![]);
        let shortcut = || key(egui::Key::F, egui::Modifiers::CTRL | egui::Modifiers::ALT);
        frame(&mut app, vec![shortcut()]);
        let filter = source_id.with("function-filter");
        assert!(ctx.memory(|memory| memory.has_focus(filter)));
        frame(
            &mut app,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(ctx.memory(|memory| memory.has_focus(source_id)));

        let body = if declaration == "fn" {
            "() {}"
        } else {
            "() end"
        };
        let draft = format!(
            "{}{declaration} update_first{body}\n{declaration} update_second{body}\n",
            prefix.repeat(60)
        );
        frame(
            &mut app,
            vec![
                key(egui::Key::A, egui::Modifiers::COMMAND),
                egui::Event::Paste(draft.clone()),
            ],
        );
        frame(&mut app, vec![shortcut()]);
        frame(&mut app, vec![egui::Event::Text("UPDATE".into())]);
        frame(
            &mut app,
            vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
        );
        frame(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        assert!(ctx.memory(|memory| memory.has_focus(source_id)));
        let cursor = egui::TextEdit::load_state(&ctx, source_id)
            .and_then(|state| state.cursor.char_range())
            .expect("outline sets the source cursor");
        let byte = draft.find("update_second").unwrap();
        assert_eq!(cursor.primary.index.0, draft[..byte].chars().count());
        let editor = &app.editor.script_editor;
        let open = &editor.documents[editor.active.unwrap()];
        assert_eq!(open.text, draft);
        assert!(open.is_dirty());
        assert_eq!(fs::read_to_string(root.path().join(relative))?, prefix);
    }
    Ok(())
}

#[test]
fn docked_script_edits_are_guarded_across_project_switch() -> Result<()> {
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    project(second.path())?;
    let mut app = project(first.path())?;
    let id = app.editor.assets.create_script("test")?;
    let other = app.editor.assets.create_script("other")?;
    let original = zeph_asset::load_script(first.path(), &id)?;
    app.editor
        .update_inspector(Some(InspectorEdit::EditScript(id.clone())));
    assert!(app.editor.script_editor.take_focus_request());
    app.activate_panel(crate::editor::layout::Panel::ScriptEditor)?;
    assert!(
        app.layout
            .panel_active(crate::editor::layout::Panel::ScriptEditor)
    );

    let ctx = egui::Context::default();
    let mut draw = |events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(720.0, 460.0),
                )),
                events,
                ..Default::default()
            },
            |ui| app.editor.script_editor_panel(ui),
        )
    };
    let output = draw(vec![]);
    let pos = output
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == original => {
                Some(text.visual_bounding_rect().left_top() + egui::vec2(1.0, 5.0))
            }
            _ => None,
        })
        .expect("script source rendered");
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    draw(vec![
        egui::Event::PointerMoved(pos),
        click(true),
        click(false),
    ]);
    draw(vec![egui::Event::Text("-- changed\n".into())]);
    assert!(app.editor.script_editor.is_dirty());
    assert!(!app.editor.session.is_dirty());
    assert_eq!(zeph_asset::load_script(first.path(), &id)?, original);
    app.editor
        .update_inspector(Some(InspectorEdit::EditScript(other.clone())));
    assert_eq!(app.editor.script_editor.active, Some(1));
    app.editor.script_editor.documents[1].text = "return 7".into();
    assert!(app.open_document(second.path(), Unsaved::Reject).is_err());
    app.open_document(second.path(), Unsaved::Save)?;
    assert!(!app.editor.script_editor.is_dirty());
    assert_eq!(
        zeph_asset::load_script(first.path(), &id)?,
        format!("-- changed\n{original}")
    );
    assert_eq!(zeph_asset::load_script(first.path(), &other)?, "return 7");
    Ok(())
}

#[test]
fn script_save_preserves_external_edits_and_reloads_after_asset_moves() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = project(root.path())?;
    let id = app.editor.assets.create_script("test")?;
    let other = app.editor.assets.create_script("other")?;
    let mut editor = ScriptEditor::default();
    editor.open(&app.editor.assets, id.clone())?;
    assert_eq!(
        editor.save(&mut app.editor.assets, &mut app.editor.session, 0)?,
        SaveOutcome::Unchanged
    );
    let open = &mut editor.documents[0];
    let path = open.path.clone();
    open.text = "return 2".into();
    let revision = open.revision;
    editor.open(&app.editor.assets, other.clone())?;
    let other_path = editor.documents[1].path.clone();
    editor.documents[1].text = "return 5".into();
    fs::write(&path, "return 3")?;
    assert!(
        editor
            .save_all(&mut app.editor.assets, &mut app.editor.session)
            .unwrap_err()
            .to_string()
            .contains("changed on disk")
    );
    assert_eq!(fs::read_to_string(&path)?, "return 3");
    assert_eq!(fs::read_to_string(other_path)?, "return 5");
    assert_eq!(editor.documents[0].text, "return 2");
    assert!(!editor.documents[1].is_dirty());
    assert!(editor.is_dirty());
    editor.open(&app.editor.assets, id.clone())?;
    assert_eq!(editor.active, Some(0));
    assert_eq!(editor.documents[0].revision, revision);
    assert_eq!(editor.documents.len(), 2);

    let assets = root.path().join("assets");
    let target = assets.join("renamed source.luau");
    let mut directory = zeph_asset::RuntimeAssetDir::open(&assets)?;
    directory.set_path(&id, "renamed source.luau")?;
    fs::rename(&path, &target)?;
    fs::write(
        assets.join(zeph_asset::RUNTIME_LOCATIONS_FILE),
        directory.encode()?,
    )?;
    assert!(
        editor
            .save(&mut app.editor.assets, &mut app.editor.session, 0)
            .unwrap_err()
            .to_string()
            .contains("moved on disk")
    );
    editor.apply_file_action(
        &app.editor.assets,
        &mut app.editor.session,
        0,
        FileAction::Reload,
    )?;
    let open = &mut editor.documents[0];
    assert_eq!(open.text, "return 3");
    assert_ne!(open.revision, revision);
    open.text = "return 4".into();
    assert_eq!(
        editor.save_all(&mut app.editor.assets, &mut app.editor.session)?,
        SaveOutcome::Saved
    );
    assert_eq!(
        editor.save_all(&mut app.editor.assets, &mut app.editor.session)?,
        SaveOutcome::Unchanged
    );
    assert_eq!(fs::read_to_string(target)?, "return 4");
    assert!(!path.exists());
    assert!(!editor.is_dirty());
    Ok(())
}

#[test]
fn closing_a_script_checks_dirty_state_and_keeps_other_buffers() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = project(root.path())?;
    let first = app.editor.assets.create_script("first")?;
    let second = app.editor.assets.create_script("second")?;
    let mut editor = ScriptEditor::default();
    editor.open(&app.editor.assets, first.clone())?;
    editor.documents[0].text = "return 2".into();
    editor.open(&app.editor.assets, second.clone())?;
    editor.documents[1].text = "return 3".into();

    editor.request_file_action(
        &app.editor.assets,
        &mut app.editor.session,
        1,
        FileAction::Close,
    );
    assert!(matches!(editor.pending, Some((1, FileAction::Close))));
    assert_eq!(editor.documents.len(), 2);
    editor.pending = None;
    editor.apply_file_action(
        &app.editor.assets,
        &mut app.editor.session,
        1,
        FileAction::Close,
    )?;
    assert_eq!(editor.active, Some(0));
    assert_eq!(editor.documents[0].id, first);
    assert_eq!(editor.documents[0].text, "return 2");
    assert_ne!(zeph_asset::load_script(root.path(), &second)?, "return 3");
    assert!(editor.is_dirty());
    Ok(())
}

#[test]
fn script_workspace_switches_between_dirty_buffers_from_the_sidebar() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scripts = root.path().join("assets/script");
    fs::create_dir_all(&scripts)?;
    fs::write(scripts.join("pilot.luau"), "return 1")?;
    fs::write(scripts.join("terrain.luau"), "return 1")?;
    // The watched browser retries startup scans when all asset workers are busy.
    fs::write(root.path().join("project.json"), MANIFEST)?;
    let (document, session) = Document::load(root.path())?;
    let mut editor = Editor::open_session(session, root.path(), None, None);
    editor.document = Some(document);
    let mut app = EditorApp::from_editor(editor, root.path(), None);
    let first = AssetId::parse("script/pilot")?;
    let second = AssetId::parse("script/terrain")?;
    let scan_deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !app.editor.assets.scripts().contains(&second) {
        app.editor.assets.poll();
        assert!(
            std::time::Instant::now() < scan_deadline,
            "script index scan"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let editor = &mut app.editor.script_editor;
    editor.open(&app.editor.assets, first)?;
    editor.documents[0].text = "-- pilot draft\nreturn 2".into();
    editor.filter = "terr".into();
    let ctx = egui::Context::default();
    let frame = |app: &mut EditorApp, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(920.0, 500.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.editor.script_editor_panel(ui));
            },
        )
    };
    frame(&mut app, vec![]);
    let output = frame(&mut app, vec![]);
    let first = &app.editor.script_editor.documents[0];
    let source = egui::Id::new(("luau-source", &first.path, first.revision));
    let mut state = egui::TextEdit::load_state(&ctx, source).unwrap();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(3),
            egui::text::CCursor::new(8),
        )));
    state.store(&ctx, source);
    let labels = |output: &egui::FullOutput, target: &str| {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == target => {
                    let pos = text.visual_bounding_rect().center();
                    assert!(clipped.clip_rect.contains(pos), "{target}: {pos}");
                    Some(pos)
                }
                _ => None,
            })
    };
    assert!(labels(&output, "pilot").is_none());
    let click = |app: &mut EditorApp, pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(app, vec![egui::Event::PointerMoved(pos)]);
        frame(app, vec![button(true)]);
        frame(app, vec![button(false)]);
    };
    let terrain = labels(&output, "terrain").expect("filtered script");
    click(&mut app, terrain);
    let opened = frame(&mut app, vec![]);
    assert_eq!(labels(&opened, "terrain"), Some(terrain));
    let editor = &mut app.editor.script_editor;
    assert_eq!(editor.active, Some(1));
    assert_eq!(editor.documents[1].id, second);
    editor.documents[1].text = "return 3".into();
    editor.filter.clear();
    let output = frame(&mut app, vec![]);
    let pilot = labels(&output, "pilot").expect("open script");
    click(&mut app, pilot);
    frame(&mut app, vec![]);
    assert!(ctx.memory(|memory| memory.has_focus(source)));
    frame(&mut app, vec![egui::Event::Text("new".into())]);
    let editor = &app.editor.script_editor;
    assert_eq!(editor.active, Some(0));
    assert_eq!(editor.documents[0].text, "-- new draft\nreturn 2");
    assert_eq!(editor.documents[1].text, "return 3");
    assert!(editor.documents.iter().all(ScriptDocument::is_dirty));

    let output = frame(&mut app, vec![]);
    let inactive = labels(&output, "terrain").expect("inactive dirty script");
    assert!(pilot.x < inactive.x + 4.0);
    assert!(pilot.y < inactive.y);
    for pressed in [true, false] {
        frame(
            &mut app,
            vec![
                egui::Event::PointerMoved(inactive),
                egui::Event::PointerButton {
                    pos: inactive,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let output = frame(&mut app, vec![]);
    click(
        &mut app,
        labels(&output, "Close Script").expect("script row menu"),
    );
    let editor = &app.editor.script_editor;
    assert!(matches!(editor.pending, Some((1, FileAction::Close))));
    assert_eq!(editor.active, Some(0));
    let output = frame(&mut app, vec![]);
    click(
        &mut app,
        labels(&output, "Discard Edits").expect("dirty script confirmation"),
    );
    let editor = &app.editor.script_editor;
    assert_eq!(editor.documents.len(), 1);
    assert_eq!(editor.active, Some(0));
    assert_eq!(editor.documents[0].text, "-- new draft\nreturn 2");
    assert_eq!(
        fs::read_to_string(scripts.join("terrain.luau"))?,
        "return 1"
    );

    let output = frame(&mut app, vec![]);
    assert_eq!(labels(&output, "pilot"), Some(pilot));
    assert_eq!(labels(&output, "terrain"), Some(inactive));
    let source_before = labels(&output, "-- new draft\nreturn 2").expect("active script source");
    let toggle = ctx
        .read_response(egui::Id::new("script-sidebar-toggle"))
        .expect("sidebar toggle")
        .rect
        .center();
    click(&mut app, toggle);
    let hidden = frame(&mut app, vec![]);
    assert!(app.editor.script_editor.hide_sidebar);
    assert!(labels(&hidden, "pilot").is_none());
    assert!(labels(&hidden, "terrain").is_none());
    let source_expanded = labels(&hidden, "-- new draft\nreturn 2").expect("expanded source");
    assert!(source_expanded.x < source_before.x);
    assert_eq!(source_expanded.y, source_before.y);
    click(&mut app, toggle);
    let restored = frame(&mut app, vec![]);
    assert!(!app.editor.script_editor.hide_sidebar);
    assert_eq!(labels(&restored, "pilot"), Some(pilot));
    assert_eq!(labels(&restored, "terrain"), Some(inactive));
    assert_eq!(
        labels(&restored, "-- new draft\nreturn 2"),
        Some(source_before)
    );
    Ok(())
}

#[cfg(feature = "wasm")]
#[test]
fn script_workspace_lists_unbuilt_rust_and_keeps_toolbar_height_when_switching() -> Result<()> {
    let root = tempfile::tempdir()?;
    let luau = root.path().join("assets/script/pilot.luau");
    let rust = root.path().join("source/rust/runner/src/lib.rs");
    for (path, text) in [(&luau, "return 1"), (&rust, "fn update() {}")] {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, text)?;
    }
    let mut app = project(root.path())?;
    let pilot = AssetId::parse("script/pilot")?;
    let runner = AssetId::parse("plugin/runner")?;
    app.editor.script_editor.open(&app.editor.assets, pilot)?;
    let ctx = egui::Context::default();
    let frame = |app: &mut EditorApp| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(355.0, 500.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.editor.script_editor_panel(ui));
            },
        )
    };
    let row = |output: &egui::FullOutput, target: &str| {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == target => Some(text.pos.y),
                _ => None,
            })
    };
    let luau = frame(&mut app);
    assert!(row(&luau, "Luau").is_some());
    assert!(row(&luau, "Rust").is_some());
    assert!(row(&luau, "runner").is_some());
    let toolbar = row(&luau, "Save Source").expect("Luau source toolbar");
    assert_eq!(row(&luau, "New Script…"), Some(toolbar));
    app.editor.script_editor.filter = "rust src/lib.rs".into();
    let filtered = frame(&mut app);
    assert!(row(&filtered, "runner").is_some());
    assert!(row(&filtered, "pilot").is_none());
    assert!(app.editor.assets.plugins().is_empty());
    app.editor.script_editor.open(&app.editor.assets, runner)?;
    let rust = frame(&mut app);
    assert_eq!(row(&rust, "Save Source"), Some(toolbar));
    assert_eq!(row(&rust, "Build…"), Some(toolbar));
    assert!(row(&rust, "Build Output").is_some());
    Ok(())
}

#[test]
fn shader_source_tabs_share_buffers_validate_saves_and_recover_external_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = project(root.path())?;
    let ed = &mut app.editor;
    let first = ed.session.create_project_shader(root.path(), "first")?;
    let second = ed.session.create_project_shader(root.path(), "second")?;
    let luau = ed.assets.create_script("neighbor")?;
    let dock = &mut ed.script_editor;
    dock.open(&ed.assets, first.clone())?;
    let original = dock.documents[0].saved.clone();
    let path = dock.documents[0].path.clone();
    let invalid = original.replace("return mix(", "return undefined_mix(");
    assert_ne!(original, invalid);
    dock.documents[0].text.clone_from(&invalid);
    dock.open(&ed.assets, second.clone())?;
    dock.documents[1].text.push_str("\n// second shader");
    dock.open(&ed.assets, luau)?;
    dock.documents[2].text.push_str("\n-- unsaved neighbor");
    dock.open(&ed.assets, first.clone())?;
    assert_eq!(dock.active, Some(0));
    assert_eq!(dock.documents.len(), 3);
    assert!(dock.documents[0].rust_crate_dir().is_none());
    assert!(dock.save(&mut ed.assets, &mut ed.session, 0).is_err());
    assert!(
        dock.documents[0]
            .save_error
            .as_deref()
            .unwrap()
            .contains("undefined_mix")
    );
    assert_eq!(fs::read_to_string(&path)?, original);
    assert_eq!(dock.documents[0].text, invalid);
    assert!(dock.documents[1].is_dirty() && dock.documents[2].is_dirty());
    dock.documents[0].text = format!("{original}\n// revised");
    dock.save(&mut ed.assets, &mut ed.session, 0)?;
    assert_eq!(fs::read_to_string(&path)?, dock.documents[0].text);
    assert!(dock.shader_changed && dock.documents[0].save_error.is_none());
    fs::write(&path, "broken external source")?;
    dock.documents[0].text.push_str("\n// new draft");
    assert!(dock.save(&mut ed.assets, &mut ed.session, 0).is_err());
    assert_eq!(fs::read_to_string(&path)?, "broken external source");
    dock.apply_file_action(&ed.assets, &mut ed.session, 0, FileAction::Reload)?;
    assert_eq!(dock.documents[0].text, "broken external source");
    assert!(dock.documents[0].save_error.is_some());
    dock.documents[0].text = original;
    dock.save_all(&mut ed.assets, &mut ed.session)?;
    assert!(!dock.is_dirty());
    let mut fresh = ScriptEditor::default();
    fresh.open(&ed.assets, second)?;
    assert!(fresh.documents[0].text.ends_with("// second shader"));
    Ok(())
}
