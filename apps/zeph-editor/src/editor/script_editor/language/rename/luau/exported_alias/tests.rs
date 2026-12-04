use std::sync::atomic::AtomicBool;

use super::*;
use crate::editor::script_editor::language::{Job, Overlay, rename, transport::find_executable};

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_exported_alias_rename_resolves_unsaved_imports_and_independent_types() -> Result<()> {
    let project = tempfile::tempdir()?;
    let base = project.path().join("GameModel.luau");
    let rendered = project.path().join("Rendered.luau");
    let bridge = project.path().join("Bridge.luau");
    let alternate = project.path().join("OtherModel.luau");
    let disk = [
        "--!strict\nexport type DiskName = number\nreturn 1\n",
        "--!strict\nreturn true\n",
        "--!strict\nlocal Base = require('./GameModel')\nexport type Original = Base.Original<number>\nreturn true\n",
        "--!strict\nexport type Original<T> = {text: T}\nreturn true\n",
    ];
    let exported = "--!strict\n-- 🚀 Draft\nexport type Original<T> = {value: T}\nlocal outer: Original<number> = {value = 1}\nlocal function keep<Original>(value: Original): Original return value end\ndo\n    type Original = string\n    type RenamedModel = string\n    local inner: Original = 'keep'\n    local other: RenamedModel = inner\n    print(other)\nend\nreturn keep(outer)\n";
    let consumer = "--!strict\nlocal First = require('./GameModel')\nlocal Second = require('./GameModel')\nlocal Bridge = require('./Bridge')\nlocal a: First.Original<number> = {value = 2}\nlocal b: Second.Original<number> = a\nlocal c: Bridge.Original = b\ntype Spaced = First . -- qualifier\n    Original<number>\ndo\n    local First = require('./OtherModel')\n    local other: First.Original<string> = {text = 'keep'}\n    print(other)\nend\nlocal tags = {Original = 'Original'}\nprint(tags.Original)\nreturn c\n";
    let paths = [base, rendered, bridge, alternate];
    for (path, text) in paths.iter().zip(disk) {
        std::fs::write(path, text)?;
    }
    let texts = [exported, consumer, disk[2], disk[3]];
    let uris = paths.map(|file| Url::from_file_path(file).unwrap());
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    let expected = [
        exported.replacen("Original", "RenamedModel", 2),
        consumer
            .replacen("First.Original", "First.RenamedModel", 1)
            .replace("Second.Original", "Second.RenamedModel")
            .replace("    Original<number>", "    RenamedModel<number>"),
        disk[2].replace("Base.Original", "Base.RenamedModel"),
        disk[3].to_owned(),
    ];
    for (ordinal, (active, needle)) in [
        (0, "Original<T>"),
        (0, "Original<number>"),
        (1, "Original<number> = {"),
        (1, "Original<number> = a"),
        (2, "Original<number>"),
    ]
    .into_iter()
    .enumerate()
    {
        let files = rename::lookup(
            &mut server,
            &mut open,
            Job {
                uri: uris[active].clone(),
                text: texts[active].into(),
                revision: ordinal as u64 + 1,
                cursor: Some(texts[active].find(needle).unwrap()),
                overlays: overlays(&uris, &texts, active),
            },
            "RenamedModel".into(),
        )
        .with_context(|| format!("Rename from {needle} in source {active}"))?;
        assert_eq!(files.len(), 3);
        for (index, uri) in uris.iter().enumerate() {
            let original = texts[index];
            assert_eq!(open.sources[uri].as_ref(), original);
            let updated = files
                .iter()
                .find(|file| file.uri == *uri)
                .map(|file| {
                    let source = Source::new(original);
                    let first = bytes(&source, file.edits[0].range).unwrap();
                    Draft::prepare(original, &source, first.start, "RenamedModel", &file.edits)
                        .unwrap()
                        .text
                        .to_string()
                })
                .unwrap_or_else(|| original.to_owned());
            assert_eq!(updated, expected[index]);
        }
    }
    for (uri, text) in uris.iter().zip(disk) {
        assert_eq!(std::fs::read_to_string(uri.to_file_path().unwrap())?, text);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_exported_alias_rename_rejects_capture_and_restores_overlays() -> Result<()> {
    let project = tempfile::tempdir()?;
    let path = project.path().join("Tuning.luau");
    let uri = Url::from_file_path(&path).unwrap();
    let disk = "--!strict\nexport type Original = number\nreturn 1\n";
    std::fs::write(&path, disk)?;
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    for (index, draft) in [
        "--!strict\nexport type Original = number\nexport type Updated = string\nlocal value: Original = 1\nreturn value\n",
        "--!strict\nexport type Original = number\ntype Updated = string\nlocal value: Original = 1\nreturn value\n",
        "--!nocheck\nexport type Original = number\ntype Updated = string\nlocal value: Original = 1\nreturn value\n",
        "--!nocheck\nexport type Original = number\nexport type Updated = string\nlocal value: Original = 1\nreturn value\n",
        "--!strict\nexport type Original = number\nlocal function use<Updated>() local x: Original; return x end\nreturn use\n",
        "--!strict\nexport type Original = number\nlocal fallback: Updated = 1\nreturn fallback\n",
    ].into_iter().enumerate() {
        let begin = draft.find("Original").unwrap();
        let result = rename::lookup(&mut server, &mut open, Job {
            uri: uri.clone(), text: draft.into(), revision: index as u64 + 1, cursor: Some(begin), overlays: Vec::new(),
        }, "Updated".into());
        assert!(result.is_err(), "Accepted a conflicting rename in {draft}");
        assert_eq!(open.sources[&uri].as_ref(), draft);
        assert_eq!(std::fs::read_to_string(&path)?, disk);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_exported_alias_rename_refuses_unresolved_qualified_consumers() -> Result<()> {
    let project = tempfile::tempdir()?;
    let paths = [
        project.path().join("game-model.luau"),
        project.path().join("Use.luau"),
    ];
    let exporter = "--!strict\nexport type Model = number\nreturn 1\n";
    let unresolved = "--!strict\nlocal Other = require('./missing-model')\nlocal one: Other . -- qualifier\n Model = 1\nreturn one\n";
    for (path, text) in paths.iter().zip([exporter, unresolved]) {
        std::fs::write(path, text)?;
    }
    let uris = paths.map(|file| Url::from_file_path(file).unwrap());
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    let files = [exporter, unresolved];
    let error = rename::lookup(
        &mut server,
        &mut open,
        Job {
            uri: uris[0].clone(),
            text: exporter.into(),
            revision: 1,
            cursor: Some(exporter.find("Model").unwrap()),
            overlays: overlays(&uris, &files, 0),
        },
        "Renamed".into(),
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("could not resolve the type reference Model"),
        "{error:#}"
    );
    assert_eq!(open.sources[&uris[1]].as_ref(), unresolved);

    if cfg!(windows) {
        let client = unresolved.replace("missing-model", "GAME-MODEL");
        let originals = [exporter, client.as_str()];
        open.sync(
            &mut server,
            &uris[0],
            &Arc::from(exporter),
            2,
            overlays(&uris, &originals, 0),
        )?;
        let draft = exporter.replace("Model", "DraftModel");
        let client_draft = client.replace("Model", "DraftModel");
        let draft_files = [draft.as_str(), client_draft.as_str()];
        let result = rename::lookup(
            &mut server,
            &mut open,
            Job {
                uri: uris[0].clone(),
                text: draft.clone(),
                revision: 3,
                cursor: Some(draft.find("DraftModel").unwrap()),
                overlays: overlays(&uris, &draft_files, 0),
            },
            "Renamed".into(),
        );
        match result {
            Ok(files) => assert!(
                files.iter().any(|file| file.uri == uris[1]),
                "Omitted the differently cased Windows import"
            ),
            Err(error) => assert!(
                error
                    .to_string()
                    .contains("could not resolve the type reference DraftModel")
                    || error.to_string().contains("would change which Luau type"),
                "{error:#}"
            ),
        }
        assert_eq!(open.sources[&uris[1]].as_ref(), client_draft);
    }
    Ok(())
}

fn overlays(uris: &[Url], texts: &[&str], active: usize) -> Vec<Overlay> {
    uris.iter()
        .zip(texts)
        .enumerate()
        .filter(|(index, _)| *index != active)
        .map(|(_, (uri, text))| Overlay {
            uri: uri.clone(),
            text: Arc::from(*text),
        })
        .collect()
}
