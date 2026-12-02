use std::sync::mpsc;

use super::*;
use crate::editor::script_editor::{
    ScriptDocument,
    language::{Worker, WorkerReply, diagnostics::Diagnostics},
    tests::project,
};

#[test]
fn script_hover_parses_plaintext_markdown_and_legacy_sections() {
    let response = json!({"contents": [
        "```rust\nfn score() -> i32\n```\n\n---\n\nScore documentation.",
        {"language":"luau","value":"function score(): number"},
        {"kind":"plaintext","value":"Literal ``` text"},
    ]});
    assert_eq!(
        content(&response),
        [
            Section::Code("fn score() -> i32".into()),
            Section::Text("Score documentation.".into()),
            Section::Code("function score(): number".into()),
            Section::Text("Literal ``` text".into()),
        ]
    );
    assert_eq!(
        content(&json!({"contents":{"kind":"markdown","value":"~~~luau\nnumber\n~~~"}})),
        [Section::Code("number".into())]
    );
    for response in [
        Value::Null,
        json!({"contents":[]}),
        json!({"contents":{"kind":"unknown","value":"ignored"}}),
        json!({"contents":"   "}),
    ] {
        assert!(content(&response).is_empty());
    }
    let long = format!("{}😀", "a".repeat(MAX_TEXT_BYTES - 1));
    let clipped = content(&json!({"contents": long}));
    assert_eq!(clipped, [Section::Text("a".repeat(MAX_TEXT_BYTES - 1))]);
}

#[test]
fn script_hover_debounces_coalesces_and_discards_invalidated_replies() -> anyhow::Result<()> {
    let (mut language, requests, results) = worker();
    let ctx = egui::Context::default();
    let now = Instant::now();
    language.hover.observe(Some(1), |_| Some(0..5), now);
    language.update_hover(&ctx, now + IDLE / 2);
    assert!(requests.try_recv().is_err());
    language
        .hover
        .observe(Some(4), |_| unreachable!(), now + IDLE / 2);
    language.update_hover(&ctx, now + IDLE);
    let Work::Hover(first) = requests.try_recv()? else {
        anyhow::bail!("expected initial hover");
    };
    assert_eq!(first.cursor, 1);
    assert_eq!(first.revision, language.revision);
    let moved = now + IDLE * 2;
    language.hover.observe(Some(8), |_| Some(6..10), moved);
    assert!(first.cancelled.load(Ordering::Relaxed));
    language.update_hover(&ctx, moved + IDLE);
    assert!(requests.try_recv().is_err());
    results.send(Ok(WorkerReply::Hover(vec![Section::Text("old".into())])))?;
    language.poll();
    assert!(language.hover.content().is_none());
    language.update_hover(&ctx, moved + IDLE);
    let Work::Hover(second) = requests.try_recv()? else {
        anyhow::bail!("expected latest hover");
    };
    assert_eq!(second.cursor, 8);

    language.invalidate(true);
    assert!(second.cancelled.load(Ordering::Relaxed));
    results.send(Ok(WorkerReply::Hover(vec![Section::Text(
        "wrong tab".into(),
    )])))?;
    language.poll();
    assert!(language.hover.content().is_none());
    language.token_revision = Some(language.revision);
    language.hover.observe(Some(8), |_| Some(6..10), moved);
    language.update_hover(&ctx, moved + IDLE);
    assert!(matches!(requests.try_recv()?, Work::Hover(_)));
    results.send(Ok(WorkerReply::Hover(Vec::new())))?;
    language.poll();
    assert!(language.hover.content().is_none());
    language.update_hover(&ctx, moved + IDLE * 2);
    assert!(requests.try_recv().is_err());
    results.send(Err("language server exited".into()))?;
    language.poll();
    assert!(!language.hover_supported);
    assert!(language.hover.target.is_none());
    assert!(language.hover.in_flight.is_none());
    Ok(())
}

#[test]
fn script_hover_uses_source_glyphs_and_yields_to_diagnostics_and_completion() -> anyhow::Result<()>
{
    use egui::{Event, Pos2, RawInput, Rect, Shape, text::CCursor};

    let root = tempfile::tempdir()?;
    let mut app = project(root.path())?;
    let assets = &mut app.editor.assets;
    let id = assets.create_script("hover-symbol")?;
    let mut open = ScriptDocument::load(assets, id, None)?;
    open.text = "local label = \"😀\"; score()\n-- score\n".into();
    let source = open.text.clone();
    let cursor = source.find("score").unwrap();
    let ctx = egui::Context::default();
    let (mut language, requests, results) = worker();
    let frame = |language: &mut Language, open: &mut ScriptDocument, events| {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(720.0, 360.0))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    language.edit(ui, open, open.revision);
                });
            },
        )
    };
    let widget = crate::editor::script_editor::language::source_id(&open, open.revision);
    ctx.memory_mut(|memory| memory.request_focus(widget));
    let output = frame(&mut language, &mut open, Vec::new());
    let glyph = |byte: usize| {
        let index = source[..byte].chars().count();
        let Shape::Text(text) = &output
            .shapes
            .iter()
            .find(|item| matches!(&item.shape, Shape::Text(text) if text.galley.text() == source))
            .unwrap()
            .shape
        else {
            unreachable!();
        };
        let edge = |index| text.galley.pos_from_cursor(CCursor::new(index)).center();
        edge(index).lerp(edge(index + 1), 0.6) + text.pos.to_vec2()
    };
    let has_text = |output: &egui::FullOutput, value| {
        output.shapes.iter().any(
            |item| matches!(&item.shape, Shape::Text(text) if text.galley.text().contains(value)),
        )
    };
    let point = glyph(cursor + 1);
    for pos in [glyph(source.rfind("score").unwrap()), glyph(cursor + 6)] {
        frame(&mut language, &mut open, vec![Event::PointerMoved(pos)]);
        assert!(language.hover.target.is_none());
    }
    frame(&mut language, &mut open, vec![Event::PointerMoved(point)]);
    let ready = language.hover.target.as_ref().unwrap().ready_at;
    language.update_hover(&ctx, ready);
    let Work::Hover(probe) = requests.try_recv()? else {
        anyhow::bail!("expected hover on score");
    };
    assert_eq!(probe.cursor, cursor + 1);
    let hover_text = "function score(): number";
    results.send(Ok(WorkerReply::Hover(vec![Section::Code(
        hover_text.into(),
    )])))?;
    language.poll();
    assert!(language.hover.content().is_some());
    frame(&mut language, &mut open, Vec::new());
    assert!(has_text(
        &frame(&mut language, &mut open, Vec::new()),
        hover_text
    ));

    let diagnostic = "problem at score";
    language.diagnostics = Some(Diagnostics::parse(
        language.revision,
        &source,
        json!({"items":[{
            "message":diagnostic,
            "range":{
                "start":{"line":0,"character":source[..cursor].encode_utf16().count()},
                "end":{"line":0,"character":source[..cursor + 5].encode_utf16().count()},
            },
        }]}),
    ));
    let output = frame(
        &mut language,
        &mut open,
        vec![Event::PointerMoved(glyph(cursor + 4))],
    );
    assert!(has_text(&output, diagnostic));
    assert!(!has_text(&output, hover_text));
    language.diagnostics = None;
    language.complete_at(0);
    frame(&mut language, &mut open, Vec::new());
    assert!(language.hover.target.is_none());
    assert!(matches!(requests.try_recv()?, Work::Analyze(_)));
    assert!(requests.try_recv().is_err());
    Ok(())
}

type TestResults = mpsc::Sender<Result<WorkerReply, String>>;

fn worker() -> (Language, mpsc::Receiver<Work>, TestResults) {
    let (jobs, requests) = mpsc::sync_channel(1);
    let (results, replies) = mpsc::channel();
    (
        Language {
            worker: Some(Worker {
                jobs,
                replies,
                cancelled: Arc::default(),
            }),
            hover_supported: true,
            token_revision: Some(0),
            ..Default::default()
        },
        requests,
        results,
    )
}
