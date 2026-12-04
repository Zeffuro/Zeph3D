use std::sync::{atomic::AtomicBool, mpsc};

use super::*;
use crate::editor::script_editor::language::{Worker, WorkerReply};

fn text_edit() -> Value {
    json!({
        "range": {"start": {"line": 0, "character": 2}, "end": {"line": 0, "character": 5}},
        "newText": "renamed"
    })
}

#[test]
fn semantic_rename_decodes_both_workspace_edit_forms() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = Url::from_file_path(root.path().join("first script.luau")).unwrap();
    let target = Url::from_file_path(root.path().join("other script.luau")).unwrap();
    let versions = HashMap::from([(source.clone(), 7)]);
    let forms = [
        json!({"changes": {(target.as_str()): [text_edit()], (source.as_str()): [text_edit(), text_edit()]}}),
        json!({"documentChanges": [
            {"textDocument": {"uri": target.as_str(), "version": null}, "edits": [text_edit()]},
            {"textDocument": {"uri": source.as_str(), "version": 7}, "edits": [text_edit()]}
        ]}),
    ];
    for form in forms {
        let files = workspace_edits(form, &versions)?;
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].uri, source);
        assert_eq!(files[1].uri, target);
        assert_eq!(files[0].edits.len(), 1);
        assert_eq!(files[0].edits[0].range.start.character, 2);
        assert_eq!(files[1].edits[0].new_text, "renamed");
    }
    assert!(workspace_edits(Value::Null, &versions)?.is_empty());
    Ok(())
}

#[test]
#[cfg(windows)]
fn semantic_rename_normalizes_windows_uri_aliases_before_version_matching() -> Result<()> {
    let source = Url::from_file_path(r"F:\Project Root\src\lib.rs").unwrap();
    let encoded = "file:///f%3A/Project%20Root/src/lib.rs";
    let lowercase = "file:///f:/Project%20Root/src/lib.rs";
    let versions = HashMap::from([(source.clone(), 7)]);
    for alias in [encoded, lowercase] {
        let files = workspace_edits(
            json!({"documentChanges": [
                {"textDocument": {"uri": alias, "version": 7}, "edits": [text_edit()]}
            ]}),
            &versions,
        )?;
        assert_eq!(files[0].uri, source);
    }
    let aliases = json!({"changes": {(encoded): [text_edit()], (lowercase): [text_edit()]}});
    assert!(workspace_edits(aliases, &versions).is_err());
    Ok(())
}

#[test]
fn semantic_rename_rejects_ambiguous_stale_or_non_text_workspace_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let source = Url::from_file_path(root.path().join("script.rs")).unwrap();
    let versions = HashMap::from([(source.clone(), 7)]);
    let document = |version| json!({"textDocument": {"uri": source.as_str(), "version": version}, "edits": [text_edit()]});
    let mut invalid_range = text_edit();
    invalid_range["range"]["start"]["character"] = json!(6);
    let mut annotated_edit = text_edit();
    annotated_edit["annotationId"] = json!("confirmation");
    for malformed in [
        json!({"changes": {}, "documentChanges": [document(7)]}),
        json!({"documentChanges": [document(6)]}),
        json!({"documentChanges": [{"textDocument": {"uri": source.as_str(), "version": null}, "edits": [text_edit()]}]}),
        json!({"documentChanges": [document(7), document(7)]}),
        json!({"documentChanges": [document(7), {"kind": "create", "uri": source.as_str()}]}),
        json!({"documentChanges": [document(7), {"kind": "rename", "oldUri": source.as_str(), "newUri": source.as_str()}]}),
        json!({"documentChanges": [document(7), {"kind": "delete", "uri": source.as_str()}]}),
        json!({"documentChanges": [{"textDocument": {"uri": source.as_str()}, "edits": [text_edit()]}]}),
        json!({"changes": {(source.as_str()): [invalid_range]}}),
        json!({"changes": {(source.as_str()): [annotated_edit]}}),
        json!({"changes": {"https://example.test/script.rs": [text_edit()]}}),
        json!({"changes": {(format!("{source}#fragment")): [text_edit()]}}),
    ] {
        assert!(
            workspace_edits(malformed.clone(), &versions).is_err(),
            "accepted {malformed}"
        );
    }
    assert!(workspace_edits(json!({"documentChanges": [document(7)]}), &HashMap::new()).is_err());
    Ok(())
}

#[test]
fn semantic_rename_only_delivers_the_current_request() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("script.luau");
    let source = "local count = 1";
    let ctx = egui::Context::default();
    let (jobs, requests) = mpsc::sync_channel(1);
    let (results, replies) = mpsc::channel();
    let mut language = Language {
        worker: Some(Worker {
            jobs,
            replies,
            cancelled: Arc::new(AtomicBool::new(false)),
        }),
        ..Default::default()
    };
    assert!(!language.can_rename(source));
    results.send(Ok(WorkerReply::RenameSupported))?;
    language.poll();
    assert!(language.can_rename(source));

    let queue = |language: &mut Language, name: &str| -> Result<_> {
        let cursor = source.find("count").unwrap();
        language.rename_at(cursor, name.to_owned(), std::iter::empty(), &ctx);
        language.update_rename(&path, source, &ctx);
        assert!(language.rename_pending());
        let Work::Rename {
            request,
            job,
            new_name,
        } = requests.try_recv()?
        else {
            anyhow::bail!("unexpected work");
        };
        assert_eq!(new_name, name);
        assert_eq!(job.text, source);
        assert_eq!(job.cursor, Some(cursor));
        Ok(request)
    };
    let cancelled = queue(&mut language, "first")?;
    language.cancel_rename();
    let current = queue(&mut language, "second")?;
    results.send(Ok(WorkerReply::Rename {
        request: cancelled,
        result: Ok(Vec::new()),
    }))?;
    language.poll();
    assert!(language.take_rename().is_none());
    assert!(language.rename_pending());
    results.send(Ok(WorkerReply::Rename {
        request: current,
        result: Ok(Vec::new()),
    }))?;
    language.poll();
    assert!(!language.rename_pending());
    assert!(language.take_rename().unwrap()?.is_empty());

    let stale = queue(&mut language, "third")?;
    language.invalidate(false);
    results.send(Ok(WorkerReply::Rename {
        request: stale,
        result: Ok(Vec::new()),
    }))?;
    language.poll();
    assert!(language.take_rename().is_none());
    assert!(!language.rename_pending());

    queue(&mut language, "fourth")?;
    results.send(Err("script server stopped".into()))?;
    language.poll();
    assert!(!language.can_rename(source));
    assert!(language.take_rename().unwrap().is_err());
    Ok(())
}

#[test]
fn semantic_rename_uses_exact_overlays_only_for_the_rename_job() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("main.rs");
    let helper = root.path().join("helper.rs");
    let closed = root.path().join("closed.rs");
    let helper_uri = Url::from_file_path(&helper).unwrap();
    let closed_uri = Url::from_file_path(&closed).unwrap();
    let source = "let original = 1;";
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
    language.set_overlays(std::iter::once((helper.as_path(), "ordinary overlay")));
    language.token_revision = Some(language.revision);
    language.pending_at = None;
    language.pending_diagnostics = None;
    language.rename_at(
        4,
        "renamed".into(),
        [
            (helper, "exact helper snapshot".into()),
            (closed, "exact closed snapshot".into()),
        ]
        .into_iter(),
        &ctx,
    );
    language.update_rename(&path, source, &ctx);
    let Work::Rename { job, .. } = requests.try_recv()? else {
        anyhow::bail!("expected rename work");
    };
    assert_eq!(job.text, source);
    assert_eq!(job.cursor, Some(4));
    assert_eq!(job.overlays.len(), 2);
    assert_eq!(job.overlays[0].uri, helper_uri);
    assert_eq!(job.overlays[0].text.as_ref(), "exact helper snapshot");
    assert_eq!(job.overlays[1].uri, closed_uri);
    assert_eq!(job.overlays[1].text.as_ref(), "exact closed snapshot");

    let next = language
        .pending_at
        .context("ordinary analysis was not scheduled")?;
    language.update_at(&path, source, &ctx, next);
    let Work::Analyze(job) = requests.try_recv()? else {
        anyhow::bail!("expected ordinary analysis");
    };
    assert_eq!(job.overlays.len(), 1);
    assert_eq!(job.overlays[0].uri, helper_uri);
    assert_eq!(job.overlays[0].text.as_ref(), "ordinary overlay");
    Ok(())
}
