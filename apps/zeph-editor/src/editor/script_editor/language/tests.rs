use std::time::Duration;

use super::*;
use crate::editor::{assets::AssetBrowser, script_editor::ScriptEditor};

#[test]
fn language_worker_failure_releases_pending_completion() -> Result<()> {
    let (jobs, _requests) = mpsc::sync_channel(1);
    let (results, replies) = mpsc::channel();
    let mut language = Language {
        worker: Some(Worker {
            jobs,
            replies,
            cancelled: Arc::new(AtomicBool::new(false)),
        }),
        ..Default::default()
    };
    language.complete_at(4);
    language.requested_cursor = Some((language.revision, 4));
    results.send(Err("server stopped".into()))?;
    language.poll();
    assert!(language.worker.is_none());
    assert!(language.requested_cursor.is_none());
    assert!(language.pending_completion.is_none());
    assert!(!language.completion_menu);
    Ok(())
}

#[test]
fn language_diagnostics_wait_for_idle_without_delaying_completion() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("motion.luau");
    let ctx = egui::Context::default();
    let (jobs, requests) = mpsc::sync_channel(2);
    let (_results, replies) = mpsc::channel();
    let mut language = Language {
        worker: Some(Worker {
            jobs,
            replies,
            cancelled: Arc::new(AtomicBool::new(false)),
        }),
        ..Default::default()
    };
    language.invalidate(false);
    language.set_diagnostic_idle(Duration::from_millis(500));
    let deadline = language
        .pending_diagnostics
        .as_ref()
        .unwrap()
        .ready_at(language.diagnostic_idle());
    language.complete_at(0);
    language.update_at(
        &path,
        "return {}",
        &ctx,
        deadline - Duration::from_millis(100),
    );
    assert!(matches!(
        requests.try_recv()?,
        Work::Analyze(Job {
            cursor: Some(0),
            ..
        })
    ));
    assert!(requests.try_recv().is_err());
    language.update_at(
        &path,
        "return {}",
        &ctx,
        deadline - Duration::from_millis(1),
    );
    assert!(requests.try_recv().is_err());
    language.update_at(&path, "return {}", &ctx, deadline);
    assert!(
        matches!(requests.try_recv()?, Work::Diagnose(revision) if revision == language.revision)
    );
    language.update_at(&path, "return {}", &ctx, deadline + DIAGNOSTIC_IDLE);
    assert!(requests.try_recv().is_err());
    language.invalidate(false);
    language.set_diagnostic_idle(Duration::ZERO);
    language.update(&path, "return nil", &ctx);
    assert!(matches!(requests.try_recv()?, Work::Analyze(_)));
    assert!(
        matches!(requests.try_recv()?, Work::Diagnose(revision) if revision == language.revision)
    );
    Ok(())
}

#[test]
fn language_automatic_completion_uses_latest_typed_prefix_after_the_pause() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("motion.luau");
    let ctx = egui::Context::default();
    let (jobs, requests) = mpsc::sync_channel(2);
    let (_results, replies) = mpsc::channel();
    let mut language = Language {
        worker: Some(Worker {
            jobs,
            replies,
            cancelled: Arc::new(AtomicBool::new(false)),
        }),
        ..Default::default()
    };
    language.set_diagnostic_idle(Duration::ZERO);
    language.invalidate(false);
    language.complete_after_typing(9, false);
    let deadline = language.pending_completion.as_ref().unwrap().ready_at;
    language.update_at(
        &path,
        "return ac",
        &ctx,
        deadline - Duration::from_millis(1),
    );
    assert!(matches!(
        requests.try_recv()?,
        Work::Analyze(Job { cursor: None, .. })
    ));
    assert!(matches!(requests.try_recv()?, Work::Diagnose(_)));
    assert!(requests.try_recv().is_err());

    language.invalidate(false);
    language.complete_after_typing(10, false);
    let latest = language.pending_completion.as_ref().unwrap().ready_at;
    language.update_at(&path, "return act", &ctx, latest);
    assert!(matches!(
        requests.try_recv()?,
        Work::Analyze(Job { cursor: Some(10), text, .. }) if text == "return act"
    ));
    assert!(matches!(requests.try_recv()?, Work::Diagnose(_)));
    language.close_completions();
    assert!(language.pending_completion.is_none());
    assert!(language.requested_cursor.is_none());
    Ok(())
}

#[test]
fn language_server_offsets_follow_utf16_with_unicode_and_crlf() {
    let text = "😀 xyz\r\nlocal actor.ix\r\n";
    let source = Source::new(text);
    let cursor = text.find(".ix").unwrap() + 2;
    let position = source.position(cursor).unwrap();
    assert_eq!(
        serde_json::to_value(position).unwrap(),
        json!({"line": 1, "character": 13})
    );
    let items = protocol::completions(
        &source,
        cursor,
        json!({"items": [{
            "label": "id",
            "textEdit": {
                "newText": "id",
                "range": { "start": {"line":1, "character":12}, "end": {"line":1, "character":14} }
            }
        }]}),
    );
    assert_eq!(items.len(), 1);
    assert_eq!(&text[items[0].range.clone()], "ix");
    let tokens = protocol::tokens(
        &source,
        &["ignored".into(), "type".into()],
        json!({
            "data": [0, 0, 2, 0, 0, 0, 3, 3, 1, 0, 1, 6, 5, 1, 0]
        }),
    );
    let words: Vec<_> = tokens
        .iter()
        .map(|token| &text[token.bytes.clone()])
        .collect();
    assert_eq!(words, ["xyz", "actor"]);
}

#[test]
fn language_server_ignores_stale_completion_results() {
    let (jobs, _) = mpsc::sync_channel(1);
    let (send, replies) = mpsc::channel();
    let source = "actor.";
    let mut language = Language {
        worker: Some(Worker {
            jobs,
            replies,
            cancelled: Arc::new(AtomicBool::new(false)),
        }),
        revision: 3,
        requested_cursor: Some((3, 6)),
        ..Default::default()
    };
    let reply = |revision, cursor| Analysis {
        revision,
        cursor: Some(cursor),
        source: source.into(),
        tokens: Vec::new(),
        completions: vec![Completion {
            label: "id".into(),
            detail: None,
            range: 6..6,
            text: "id".into(),
        }],
    };
    send.send(Ok(WorkerReply::Analysis(reply(2, 6)))).unwrap();
    send.send(Ok(WorkerReply::Diagnostics(Diagnostics::parse(
        2,
        source,
        Value::Null,
    ))))
    .unwrap();
    language.poll();
    assert!(language.reply.is_none());
    assert!(language.diagnostics.is_none());
    send.send(Ok(WorkerReply::Analysis(reply(3, 5)))).unwrap();
    language.poll();
    assert!(language.reply.as_ref().unwrap().completions.is_empty());
    send.send(Ok(WorkerReply::Analysis(reply(3, 6)))).unwrap();
    language.poll();
    assert_eq!(language.reply.unwrap().completions[0].label, "id");
}

#[test]
fn language_server_diagnostics_preserve_unicode_ranges_and_severity() {
    use diagnostics::{Mark, Severity};
    let text = "😀 xyz!\r\n";
    let diagnostic = |start, end, severity| {
        json!({
            "message": "Test message", "severity": severity,
            "range": { "start": {"line": 0, "character": start}, "end": {"line": 0, "character": end} }
        })
    };
    let report = Diagnostics::parse(
        10,
        text,
        json!({
            "items": [diagnostic(3, 6, 2), diagnostic(4, 5, 1), diagnostic(7, 7, 3), diagnostic(1, 2, 2)]
        }),
    );
    assert_eq!(report.items.len(), 3); // A surrogate interior is not a character boundary.
    assert_eq!(report.items[0].severity, Severity::Error);
    assert_eq!(&text[report.items[0].bytes.clone()], "y");
    assert_eq!(
        report.marks,
        [
            Mark {
                bytes: 5..6,
                severity: Severity::Warning
            },
            Mark {
                bytes: 6..7,
                severity: Severity::Error
            },
            Mark {
                bytes: 7..8,
                severity: Severity::Warning
            },
            Mark {
                bytes: 8..9,
                severity: Severity::Note
            },
        ]
    );
}

#[test]
#[cfg(feature = "luau")]
#[ignore = "requires a local luau-lsp executable"]
fn docked_luau_host_api_completes_callback_and_filters_runtime_bindings() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("motion.luau");
    let uri = Url::from_file_path(&path).unwrap();
    let executable = transport::find_executable()?;
    let mut server = Server::start(&executable, root.path(), Arc::new(AtomicBool::new(false)))?;
    let mut open = OpenDocuments::default();
    let source = r#"--!strict
local update: ZephEntityUpdate = function(tick, actors, speed)
    local actor = actors[1]
    return {{actor.id, actor.x + math.cos(tick) * speed, actor[3], actor.z}}
end
return update
"#;
    let mut vm = zeph_luau::Script::new(
        "motion",
        source,
        zeph_luau::Capabilities {
            read_positions: true,
            move_actors: true,
        },
    )?;
    let actors = [zeph_luau::Actor {
        id: 1,
        position: [1., 2., 3.],
        movable: true,
    }];
    assert_eq!(
        vm.step_with_speed(0, &actors, 2.)?[0].position,
        [3., 2., 3.]
    );

    for (object, expected) in [
        ("actor.", &["id", "x", "y", "z"][..]),
        (
            "math.",
            &[
                "abs", "acos", "asin", "atan2", "ceil", "clamp", "cos", "floor", "max", "min",
                "pi", "sin", "sqrt", "tan",
            ][..],
        ),
    ] {
        let reply = analyze(
            &mut server,
            &mut open,
            Job {
                uri: uri.clone(),
                text: source.into(),
                revision: 1,
                cursor: Some(source.find(object).unwrap() + object.len()),
                overlays: Vec::new(),
            },
        )?;
        let mut labels: Vec<_> = reply
            .completions
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        labels.sort_unstable();
        assert_eq!(labels, expected, "{object} completions");
        println!("{object} completions: {labels:?}");
    }

    let document = json!({"textDocument": {"uri": uri.as_str()}});
    let report = server.request("textDocument/diagnostic", document.clone())?;
    let valid = Diagnostics::parse(1, source, report);
    assert!(
        valid.items.is_empty(),
        "{:?}",
        valid
            .items
            .iter()
            .map(|item| &item.message)
            .collect::<Vec<_>>()
    );
    let invalid = source
        .replace(
            "local actor = actors[1]",
            "local actor = actors[1]\n    require(\"missing\")",
        )
        .replace("math.cos(tick)", "math.random()")
        .replace("actor.z", "actor.health");
    analyze(
        &mut server,
        &mut open,
        Job {
            uri,
            text: invalid.clone(),
            revision: 2,
            cursor: None,
            overlays: Vec::new(),
        },
    )?;
    let report = server.request("textDocument/diagnostic", document)?;
    let invalid = Diagnostics::parse(2, &invalid, report);
    for name in ["Unknown global 'require'", "Key 'random'", "Key 'health'"] {
        assert!(
            invalid.items.iter().any(|item| item.message.contains(name)),
            "Missing {name} diagnostic"
        );
    }

    let configured = r#"--!strict
type Settings = { rate: number, reverse: boolean }
local update: ZephConfiguredUpdate<Settings> = function(tick, actors, speed, settings)
    local actor = actors[1]
    return {{actor.id, actor.x + settings.rate * speed, actor.y, actor.z}}
end
return update
"#;
    let uri = Url::from_file_path(root.path().join("configured.luau")).unwrap();
    let document = json!({"textDocument": {"uri": uri.as_str()}});
    let reply = analyze(
        &mut server,
        &mut open,
        Job {
            uri,
            text: configured.into(),
            revision: 3,
            cursor: Some(configured.find("settings.").unwrap() + "settings.".len()),
            overlays: Vec::new(),
        },
    )?;
    let mut labels: Vec<_> = reply
        .completions
        .iter()
        .map(|item| item.label.as_str())
        .collect();
    labels.sort_unstable();
    assert_eq!(labels, ["rate", "reverse"]);
    let report = server.request("textDocument/diagnostic", document)?;
    assert!(Diagnostics::parse(3, configured, report).items.is_empty());
    println!("settings. completions: {labels:?}");

    assert!(!path.exists());
    println!("Typed the attached callback and rejected unavailable host bindings");
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn docked_luau_language_completion_and_highlighting_replay() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut session = crate::editor::script_editor::tests::project(root.path())?
        .editor
        .session;
    let mut assets = AssetBrowser::new(root.path());
    let id = assets.create_script("test")?;
    let mut editor = ScriptEditor::default();
    editor.open(&assets, id.clone())?;
    let open = &mut editor.documents[0];
    let original = open.text.clone();
    let target = original.find("actor.id").unwrap() + "actor".len();
    open.text.replace_range(target..target + 3, "");
    let caret = open.text[..target].chars().count();
    let ctx = egui::Context::default();
    let path = open.path.clone();
    let load_revision = open.revision;
    editor.language.start(root.path(), &ctx);
    anyhow::ensure!(
        editor.language.worker.is_some(),
        "{:?}",
        editor.language.error
    );

    let mut focus = true;
    let mut frame = |editor: &mut ScriptEditor, events, modifiers| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(880.0, 480.0),
                )),
                events,
                modifiers,
                ..Default::default()
            },
            |ui| {
                editor
                    .language
                    .prepare_luau_tools(ui.ctx(), Some(root.path()));
                if focus {
                    let id = egui::Id::new(("luau-source", &path, load_revision));
                    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(
                            egui::text::CCursor::new(caret),
                        )));
                    state.store(ui.ctx(), id);
                    ui.memory_mut(|memory| memory.request_focus(id));
                    focus = false;
                }
                editor.show(ui, &mut assets, Some(root.path()), &mut session, "main");
            },
        )
    };
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    };
    frame(&mut editor, Vec::new(), egui::Modifiers::NONE);
    frame(
        &mut editor,
        vec![egui::Event::Text(".".into())],
        egui::Modifiers::NONE,
    );
    let deadline = Instant::now() + Duration::from_secs(12);
    let select = loop {
        frame(&mut editor, Vec::new(), egui::Modifiers::NONE);
        anyhow::ensure!(
            editor.language.error.is_none(),
            "{:?}",
            editor.language.error
        );
        anyhow::ensure!(
            Instant::now() < deadline,
            "completion did not reach the editor"
        );
        if let Some(reply) = &editor.language.reply
            && let Some(index) = reply.completions.iter().position(|item| item.label == "id")
        {
            for label in ["x", "y", "z"] {
                assert!(reply.completions.iter().any(|item| item.label == label));
            }
            break index;
        }
        thread::sleep(Duration::from_millis(12));
    };
    for _ in 0..select {
        frame(
            &mut editor,
            vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            egui::Modifiers::NONE,
        );
    }
    frame(
        &mut editor,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        egui::Modifiers::NONE,
    );
    assert_eq!(editor.documents[0].text, original);
    assert_eq!(std::fs::read_to_string(&path)?, original);
    loop {
        frame(&mut editor, Vec::new(), egui::Modifiers::NONE);
        anyhow::ensure!(
            editor.language.error.is_none(),
            "{:?}",
            editor.language.error
        );
        anyhow::ensure!(
            Instant::now() < deadline,
            "semantic tokens did not reach the editor"
        );
        if let Some(reply) = &editor.language.reply {
            assert!(
                reply
                    .tokens
                    .iter()
                    .any(|token| &original[token.bytes.clone()] == "id")
            );
            println!(
                "completed actor.id and received {} semantic spans",
                reply.tokens.len()
            );
            break;
        }
        thread::sleep(Duration::from_millis(12));
    }
    let backspace = || key(egui::Key::Backspace, egui::Modifiers::NONE);
    frame(
        &mut editor,
        vec![backspace(), backspace(), egui::Event::Text("health".into())],
        egui::Modifiers::NONE,
    );
    assert!(editor.documents[0].text.contains("actor.health"));
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let output = frame(&mut editor, Vec::new(), egui::Modifiers::NONE);
        anyhow::ensure!(
            editor.language.error.is_none(),
            "{:?}",
            editor.language.error
        );
        anyhow::ensure!(
            Instant::now() < deadline,
            "missing field diagnostic did not reach the editor"
        );
        if let Some(report) = &editor.language.diagnostics {
            let buffer = &editor.documents[0].text;
            let item = report
                .items
                .iter()
                .find(|item| item.severity == diagnostics::Severity::Error)
                .context("missing type error")?;
            assert!(item.message.contains("health"), "{}", item.message);
            assert!(buffer[item.bytes.clone()].contains("health"));
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|entry| shows_underlined_text(&entry.shape, "health"))
            );
            println!("reported invalid actor.health and underlined it in the source");
            break;
        }
        thread::sleep(Duration::from_millis(12));
    }
    let mut fix = vec![backspace(); "health".len()];
    fix.push(egui::Event::Text("id".into()));
    frame(&mut editor, fix, egui::Modifiers::NONE);
    assert_eq!(editor.documents[0].text, original);
    assert!(editor.language.diagnostics.is_none());
    loop {
        frame(&mut editor, Vec::new(), egui::Modifiers::NONE);
        anyhow::ensure!(
            editor.language.error.is_none(),
            "{:?}",
            editor.language.error
        );
        anyhow::ensure!(Instant::now() < deadline, "fixed buffer was not rechecked");
        if let Some(report) = &editor.language.diagnostics {
            assert!(report.items.is_empty());
            break;
        }
        thread::sleep(Duration::from_millis(12));
    }
    assert_eq!(std::fs::read_to_string(&path)?, original);
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn docked_luau_automatic_identifier_completion_renders_an_inline_suffix_and_accepts_tab()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let mut session = crate::editor::script_editor::tests::project(root.path())?
        .editor
        .session;
    let mut assets = AssetBrowser::new(root.path());
    let id = assets.create_script("test")?;
    let (path, _) = assets.read_script(&id)?;
    let original = "local requestedActor = 1\nreturn \n";
    std::fs::write(&path, original)?;
    let mut editor = ScriptEditor::default();
    editor.open(&assets, id)?;
    let revision = editor.documents[0].revision;
    let ctx = egui::Context::default();
    editor.language.start(root.path(), &ctx);
    anyhow::ensure!(
        editor.language.worker.is_some(),
        "{:?}",
        editor.language.error
    );

    let id = egui::Id::new(("luau-source", &path, revision));
    let mut state = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(original.len() - 1),
        )));
    state.store(&ctx, id);
    ctx.memory_mut(|memory| memory.request_focus(id));
    let mut frame = |editor: &mut ScriptEditor, events, modifiers| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(880.0, 480.0),
                )),
                events,
                modifiers,
                ..Default::default()
            },
            |ui| {
                editor
                    .language
                    .prepare_luau_tools(ui.ctx(), Some(root.path()));
                editor.show(ui, &mut assets, Some(root.path()), &mut session, "main");
            },
        )
    };
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    };
    let find_text = |output: &egui::FullOutput, text: &str| {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(glyph) if glyph.galley.text() == text => {
                    Some((glyph.pos, glyph.galley.rect, clipped.clip_rect))
                }
                _ => None,
            })
    };
    let none = egui::Modifiers::NONE;
    frame(&mut editor, Vec::new(), none);
    let typed = frame(
        &mut editor,
        vec![egui::Event::Text("requestedA".into())],
        none,
    );
    let buffer = editor.documents[0].text.clone();
    assert!(buffer.ends_with("return requestedA\n"), "{buffer:?}");
    let initial_layout = find_text(&typed, &buffer).unwrap();
    assert!(editor.language.pending_completion.is_some());
    assert!(find_text(&typed, "ctor").is_none());
    let deadline = Instant::now() + Duration::from_secs(12);
    let suggestion = loop {
        let output = frame(&mut editor, Vec::new(), none);
        anyhow::ensure!(
            editor.language.error.is_none(),
            "{:?}",
            editor.language.error
        );
        anyhow::ensure!(
            Instant::now() < deadline,
            "automatic suffix did not reach the editor"
        );
        if find_text(&output, "ctor").is_some() {
            break output;
        }
        thread::sleep(Duration::from_millis(12));
    };
    assert_eq!(find_text(&suggestion, &buffer), Some(initial_layout));
    assert_eq!(editor.documents[0].text, buffer);

    let dismiss = frame(&mut editor, vec![key(egui::Key::Escape, none)], none);
    assert!(find_text(&dismiss, "ctor").is_none());
    assert_eq!(editor.documents[0].text, buffer);
    assert!(ctx.memory(|memory| memory.has_focus(id)));
    frame(&mut editor, vec![egui::Event::Text("c".into())], none);
    assert!(editor.documents[0].text.ends_with("return requestedAc\n"));
    assert!(editor.language.pending_completion.is_some());
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let output = frame(&mut editor, Vec::new(), none);
        anyhow::ensure!(
            editor.language.error.is_none(),
            "{:?}",
            editor.language.error
        );
        anyhow::ensure!(
            Instant::now() < deadline,
            "new prefix did not receive a suffix"
        );
        if find_text(&output, "tor").is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(12));
    }
    frame(&mut editor, vec![key(egui::Key::Tab, none)], none);
    assert!(
        editor.documents[0]
            .text
            .ends_with("return requestedActor\n")
    );
    assert_eq!(std::fs::read_to_string(&path)?, original);
    println!(
        "Rendered a separate inline suffix, dismissed it and completed the updated prefix with Tab"
    );
    Ok(())
}

fn shows_underlined_text(shape: &egui::Shape, word: &str) -> bool {
    match shape {
        egui::Shape::Text(text) => text.galley.job.sections.iter().any(|section| {
            section.format.underline.width > 0.0
                && text.galley.text()
                    [usize::from(section.byte_range.start)..usize::from(section.byte_range.end)]
                    .contains(word)
        }),
        egui::Shape::Vec(shapes) => shapes
            .iter()
            .any(|shape| shows_underlined_text(shape, word)),
        _ => false,
    }
}
