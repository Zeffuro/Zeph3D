use std::sync::{Arc, atomic::AtomicBool, mpsc};

use super::*;
#[cfg(feature = "wasm")]
use crate::editor::script_editor::ScriptEditor;
use crate::editor::script_editor::{ScriptDocument, language::Worker, tests::project};
use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};
#[cfg(feature = "wasm")]
use zeph_asset::AssetId;

#[test]
fn script_definition_parses_utf16_locations_and_rejects_invalid_ranges() {
    let uri = "file:///project/actor.luau";
    let range = |start, end| {
        json!({
            "start": {"line": 1, "character": start},
            "end": {"line": 1, "character": end},
        })
    };
    let text = "local y\r\n😀 actor()";
    let location = json!({"uri":uri,"range":range(3, 8)});
    assert_eq!(
        locations(location).pop().unwrap().byte(text),
        text.find("actor")
    );
    let targets = locations(json!([
        {"targetUri":uri,"targetRange":range(0, 10),"targetSelectionRange":range(3, 8)},
        {"uri":"https://example.com/actor.luau","range":range(3, 8)},
        {"uri":uri,"range":range(1, 8)},
        {"uri":uri,"range":range(8, 3)},
    ]));
    let offsets = targets
        .into_iter()
        .map(|location| location.byte(text))
        .collect::<Vec<_>>();
    assert_eq!(offsets, vec![text.find("actor"), None, None]);
    assert!(locations(Value::Null).is_empty());
}

#[test]
fn script_definition_ignores_superseded_and_invalidated_requests() {
    let mut definition = Definition::default();
    definition.queue(0);
    let old = definition.next_request;
    definition.queue(2);
    let current = definition.next_request;
    definition.state = Some(State::Sent(current));
    definition.receive(old, Ok(Vec::new()));
    assert!(definition.take_locations().is_none());
    definition.receive(current, Ok(Vec::new()));
    assert!(definition.take_locations().is_some());
    definition.state = Some(State::Sent(current));
    definition.clear();
    definition.receive(current, Ok(Vec::new()));
    assert!(definition.take_locations().is_none());
}

#[test]
fn script_definition_uses_the_clicked_glyph_and_keeps_other_shortcuts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut app = project(root.path())?;
    let assets = &mut app.editor.assets;
    let id = assets.create_script("definition-click")?;
    let mut open = ScriptDocument::load(assets, id, None)?;
    open.text = "local function helper() end\nreturn helper".into();
    let reference = open.text.rfind("helper").unwrap();
    let revision = open.revision;
    let ctx = egui::Context::default();
    let (jobs, requests) = mpsc::sync_channel(1);
    let (_results, replies) = mpsc::channel();
    let mut language = Language {
        worker: Some(Worker {
            jobs,
            replies,
            cancelled: Arc::new(AtomicBool::new(false)),
        }),
        ..Default::default()
    };
    let mut frame = |modifiers, events| {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(720.0, 320.0))),
                modifiers,
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    language.edit(ui, &mut open, revision);
                });
            },
        )
    };
    let output = frame(Modifiers::NONE, Vec::new());
    let glyph = |index| {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Text(text) if text.galley.text().contains("return helper") => Some(
                    text.galley
                        .pos_from_cursor(egui::text::CCursor::new(index))
                        .center()
                        + text.pos.to_vec2(),
                ),
                _ => None,
            })
            .unwrap()
    };
    let click = |pos, modifiers, pressed| {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers,
            },
        ]
    };
    // A hit on the right side of the last letter is still a hit on the symbol.
    let point = glyph(reference + 5).lerp(glyph(reference + 6), 0.8);
    for (modifiers, pos) in [
        (Modifiers::CTRL | Modifiers::SHIFT, point),
        (Modifiers::NONE, point),
        (Modifiers::CTRL, point + egui::vec2(25.0, 0.0)),
    ] {
        for pressed in [true, false] {
            frame(modifiers, click(pos, modifiers, pressed));
        }
        assert!(requests.try_recv().is_err());
    }
    for pressed in [true, false] {
        frame(Modifiers::CTRL, click(point, Modifiers::CTRL, pressed));
    }
    assert!(
        matches!(requests.try_recv().expect("Ctrl+click definition request"), Work::Define { job: Job { cursor: Some(cursor), .. }, .. } if cursor == reference + 5)
    );
    frame(
        Modifiers::NONE,
        vec![Event::Key {
            key: Key::F12,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(
        matches!(requests.try_recv().expect("F12 definition request"), Work::Define { job: Job { cursor: Some(cursor), .. }, .. } if cursor == reference + 5)
    );
    Ok(())
}

#[cfg(feature = "wasm")]
#[test]
fn script_definition_opens_checked_rust_drafts_and_rejects_outside_sources() -> Result<()> {
    use std::fs;

    let root = tempfile::tempdir()?;
    let src = root.path().join("source/rust/motion/src");
    let outside = root.path().join("outside.rs");
    fs::create_dir_all(&src)?;
    fs::write(src.join("lib.rs"), "mod helper;")?;
    fs::write(src.join("helper.rs"), "pub fn helper() {}")?;
    fs::write(&outside, "pub fn outside() {}")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, src.join("linked.rs"))?;

    let app = project(root.path())?;
    let assets = &app.editor.assets;
    let id = AssetId::parse("plugin/motion")?;
    let mut editor = ScriptEditor::default();
    editor.open_source(assets, id.clone(), Some("helper.rs".into()))?;
    editor.documents[0].text = "// 😀 moved declaration\r\npub fn helper() {}".into();
    editor.open(assets, id)?;
    let source = editor.active.unwrap();
    let location = |path: &Path, line| {
        Location::parse(json!({
            "uri": Url::from_file_path(path).unwrap().as_str(),
            "range":{"start":{"line":line,"character":7}, "end":{"line":line,"character":13}},
        }))
        .unwrap()
    };
    let mut invalid = vec![outside];
    if cfg!(unix) {
        invalid.push(src.join("linked.rs"));
    }
    let definition = &mut editor.rust_language.definition;
    definition.state = Some(State::Ready(
        invalid.iter().map(|path| location(path, 0)).collect(),
    ));
    let ctx = egui::Context::default();
    editor.follow_definition(&ctx, assets, Some(root.path()));
    assert_eq!(editor.active, Some(source));
    assert_eq!(editor.documents.len(), 2);
    editor.rust_language.definition.state =
        Some(State::Ready(vec![location(&src.join("helper.rs"), 1)]));
    editor.follow_definition(&ctx, assets, Some(root.path()));
    assert_eq!(editor.active, Some(0));
    let target = &mut editor.documents[0];
    assert!(target.is_dirty());
    assert_eq!(
        fs::read_to_string(src.join("helper.rs"))?,
        "pub fn helper() {}"
    );
    let _ = ctx.run_ui(RawInput::default(), |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            editor.rust_language.edit(ui, target, target.revision);
        });
    });
    let source_id = super::super::source_id(target, target.revision);
    let caret = egui::TextEdit::load_state(&ctx, source_id)
        .unwrap()
        .cursor
        .char_range()
        .unwrap()
        .primary
        .index
        .0;
    assert_eq!(caret, "// 😀 moved declaration\r\npub fn ".chars().count());
    Ok(())
}
