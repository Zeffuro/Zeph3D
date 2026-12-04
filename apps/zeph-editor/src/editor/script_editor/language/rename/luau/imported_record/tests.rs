use std::sync::{Arc, atomic::AtomicBool};

use anyhow::{Context, Result};
use url::Url;

use super::super::{Draft, OpenDocuments, Server, Source, bytes};
use crate::editor::script_editor::language::{Job, Overlay, rename, transport::find_executable};

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_imported_record_rename_previews_exact_edits_and_restores_overlays() -> Result<()> {
    let project = tempfile::tempdir()?;
    let paths = ["Model.luau", "Consumer.luau", "Peer.luau", "Other.luau"]
        .map(|name| project.path().join(name));
    let templates = [
        r#"--!strict
-- Unsaved model
export type Record<T> = { __field_: T?, occupied: number? }
local own: Record<number> = { __field_ = 1 }
return own.__field_
"#,
        r#"--!strict
local M = require("./Model")
local A = require("./Model")
local O = require("./Other")
local one: M.Record<number> = { __field_ = 2 }
local two: A -- second import
    . Record<number> = { ["__field_"] = 3 }
local other: O.Record<number> = { original = 4 }
local plain = { original = 5 }
do
    local one = { original = 6 }
    print(one.original)
end
do
    local M = require("./Other")
    local shadow: M.Record<number> = { original = 7 }
    print(shadow.original)
end
one.__field_ = 8
two["__field_"] = 9
local copy = one
print(copy.__field_)
print("🚀", one.__field_, two["__field_"])
local function score(multiplier: number, x: M.Record<number>): number
    x.__field_ = (x["__field_"] or 0) * multiplier
    local scored = x
    return scored.__field_ or 0
end
print(score(2, { __field_ = 11 }), score(3, { ["__field_"] = 12 }))
do
    local function score(multiplier: number, x: O.Record<number>): number
        return multiplier * (x.original or 0)
    end
    print(score(2, { original = 13 }))
end
return other.original, plain.original
"#,
        r#"--!strict
local M = require("./Model")
local peer: M.Record<number> = { __field_ = 10 }
local function make(first: boolean): M.Record<number>
    local function independent()
        return { original = 14 }
    end
    print(independent().original)
    if first then
        return { __field_ = 15 }
    end
    return { ["__field_"] = 16 }
end
local result = make(true)
result["__field_"] = 17
local made = result
local typed_row: M.Record<number> = make(false)
typed_row.__field_ = 18
return peer.__field_, result.__field_, made["__field_"], typed_row["__field_"]
"#,
        "--!strict\nexport type Record<T> = { original: T?, occupied: number? }\nreturn true\n",
    ];
    let originals = templates.map(|text| text.replace("__field_", "original"));
    let expected = templates.map(|text| text.replace("__field_", "updated_field"));
    let disk = [
        "--!strict\nexport type Record<T> = { on_disk: T? }\nreturn false\n",
        "--!strict\nreturn false\n",
        "--!strict\nreturn true\n",
        templates[3],
    ];
    for (path, text) in paths.iter().zip(disk) {
        std::fs::write(path, text)?;
    }

    let uris = paths
        .each_ref()
        .map(|path| Url::from_file_path(path).unwrap());
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    let mut revision = 0;
    let mut lookup = |texts: &[String], active, cursor, name: &str| {
        revision += 1;
        let result = rename::lookup(
            &mut server,
            &mut open,
            job(&uris, texts, revision, active, cursor),
            name.into(),
        );
        for (uri, text) in uris.iter().zip(texts) {
            assert_eq!(open.sources[uri].as_ref(), text, "{uri}");
        }
        assert_eq!(
            open.active.as_ref(),
            Some(&(uris[active].clone(), revision))
        );
        result
    };

    for (active, selection, offset) in [
        (0, "original: T?", 0),
        (0, "original = 1", 0),
        (1, "original = 2", 0),
        (1, "[\"original\"] = 3", 2),
        (1, "one.original = 8", 4),
        (1, "[\"original\"] = 9", 2),
        (1, "one.original, two", 4),
        (1, "[\"original\"])", 2),
        (1, "copy.original", 5),
        (1, "x.original =", 2),
        (1, "x[\"original\"]", 3),
        (1, "scored.original", 7),
        (1, "original = 11", 0),
        (1, "[\"original\"] = 12", 2),
        (2, "original = 15", 0),
        (2, "[\"original\"] = 16", 2),
        (2, "result[\"original\"]", 8),
        (2, "result.original", 7),
        (2, "made[\"original\"]", 6),
        (2, "typed_row.original", 10),
        (2, "typed_row[\"original\"]", 11),
    ] {
        let cursor = originals[active].find(selection).unwrap() + offset + 1;
        let files = lookup(&originals, active, cursor, "updated_field")
            .with_context(|| format!("Rename from {selection}"))?;
        assert_eq!(files.len(), 3, "{selection}");
        let drafts = [0, 1, 2].map(|index| {
            let file = files.iter().find(|file| file.uri == uris[index]).unwrap();
            let text = &originals[index];
            let source = Source::new(text);
            let at = if index == active {
                cursor
            } else {
                bytes(&source, file.edits[0].range).unwrap().start
            };
            let draft = Draft::prepare(text, &source, at, "updated_field", &file.edits).unwrap();
            assert_eq!(draft.text.as_ref(), expected[index], "{}", uris[index]);
            draft
        });
        let inverse = lookup(&expected, active, drafts[active].cursor + 1, "original")
            .with_context(|| format!("Inverse rename from {selection}"))?;
        assert_eq!(inverse.len(), 3, "{selection}");
        for (index, draft) in drafts.iter().enumerate() {
            let file = inverse.iter().find(|file| file.uri == uris[index]).unwrap();
            assert!(draft.matches(&Source::new(&expected[index]), &file.edits));
        }
    }

    for (active, selection) in [
        (0, "original: T?"),
        (1, "original = 2"),
        (1, "original = 11"),
        (2, "original = 15"),
    ] {
        let cursor = originals[active].find(selection).unwrap() + 1;
        let error = lookup(&originals, active, cursor, "occupied").unwrap_err();
        assert!(
            error.to_string().contains("already has a field"),
            "{error:#}"
        );
    }

    let consumer = &originals[1];
    let cursor = consumer.find("plain.original").unwrap() + "plain.".len() + 1;
    let files = lookup(&originals, 1, cursor, "plain_field")?;
    let [file] = files.as_slice() else {
        panic!("Plain local field rename must stay in the consumer");
    };
    assert_eq!(file.uri, uris[1]);
    let draft = Draft::prepare(
        consumer,
        &Source::new(consumer),
        cursor,
        "plain_field",
        &file.edits,
    )?;
    assert_eq!(
        draft.text.as_ref(),
        consumer
            .replace("local plain = { original", "local plain = { plain_field")
            .replace("plain.original", "plain.plain_field")
    );
    for (path, text) in paths.iter().zip(disk) {
        assert_eq!(std::fs::read_to_string(path)?, text);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_imported_record_rename_follows_forwarded_type_aliases() -> Result<()> {
    let project = tempfile::tempdir()?;
    let paths = ["Model", "First", "Second", "Consumer", "Other"]
        .map(|name| project.path().join(format!("{name}.luau")));
    let templates = [
        r#"--!strict
export type Record<T> = { __field_: T? }
type Local<T> = Record<T>
local own: Local<number> = { __field_ = 1 }
print(own.__field_)
return true
"#,
        r#"--!strict
local M = require("./Model")
export type Forwarded<T> = M.Record<T>
local first: Forwarded<number> = { ["__field_"] = 2 }
print(first.__field_)
return true
"#,
        r#"--!strict
local F = require("./First")
export type Forwarded<T> = F.Forwarded<T>
return true
"#,
        r#"--!strict
local S = require("./Second")
local O = require("./Other")
type Wrapped<T> = S.Forwarded<T>
type Independent<T> = O.Record<T>
local other: Independent<number> = { original = 3 }
local row: Wrapped<number> = { __field_ = 4 }
local function score(item: Wrapped<number>): number
    return item.__field_ or 0
end
print(score({ __field_ = 5 }), other.original)
row["__field_"] = 6
return row.__field_
"#,
        "--!strict\nexport type Record<T> = { original: T? }\nreturn true\n",
    ];
    let originals = templates.map(|text| text.replace("__field_", "original"));
    let expected = templates.map(|text| text.replace("__field_", "updated_field"));
    for (path, text) in paths.iter().zip(&originals) {
        std::fs::write(path, text)?;
    }

    let uris = paths
        .each_ref()
        .map(|path| Url::from_file_path(path).unwrap());
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    for (revision, (active, selection, offset)) in [
        (0, "original: T?", 0),
        (0, "original = 1", 0),
        (1, "[\"original\"] = 2", 2),
        (3, "original = 4", 0),
        (3, "original = 5", 0),
        (3, "item.original", 5),
        (3, "row.original", 4),
    ]
    .into_iter()
    .enumerate()
    {
        let revision = revision as u64 + 1;
        let cursor = originals[active].find(selection).unwrap() + offset + 1;
        let files = rename::lookup(
            &mut server,
            &mut open,
            job(&uris, &originals, revision, active, cursor),
            "updated_field".into(),
        )
        .with_context(|| format!("Rename from {selection}"))?;
        assert_eq!(files.len(), 3, "{selection}");
        for index in [0, 1, 3] {
            let file = files.iter().find(|file| file.uri == uris[index]).unwrap();
            let text = &originals[index];
            let source = Source::new(text);
            let at = bytes(&source, file.edits[0].range).unwrap().start;
            let draft = Draft::prepare(text, &source, at, "updated_field", &file.edits)?;
            assert_eq!(draft.text.as_ref(), expected[index], "{}", uris[index]);
            assert_eq!(
                file.edits.len(),
                templates[index].matches("__field_").count()
            );
        }
        for (uri, text) in uris.iter().zip(&originals) {
            assert_eq!(open.sources[uri].as_ref(), text);
        }
        assert_eq!(
            open.active.as_ref(),
            Some(&(uris[active].clone(), revision))
        );
    }
    for (path, text) in paths.iter().zip(&originals) {
        assert_eq!(std::fs::read_to_string(path)?, *text);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_imported_record_rename_refuses_structural_forwarding_aliases() -> Result<()> {
    let project = tempfile::tempdir()?;
    let paths = ["Model.luau", "Consumer.luau"].map(|name| project.path().join(name));
    let disk = [
        "--!strict\nexport type Record = { original: number? }\nreturn true\n",
        "--!strict\nreturn true\n",
    ];
    for (path, text) in paths.iter().zip(disk) {
        std::fs::write(path, text)?;
    }
    let uris = paths
        .each_ref()
        .map(|path| Url::from_file_path(path).unwrap());
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    let mut revision = 0;
    for expression in [
        "M.Record & { original: number?, extra: boolean? }",
        "M.Record | { original: number?, extra: boolean? }",
        "{ original: number?, extra: boolean? } | M.Record",
        "M.Record?",
        "(M.Record?)",
    ] {
        let texts = [
            disk[0].to_owned(),
            format!(
                r#"--!strict
local M = require("./Model")
type Structural = {expression}
local direct: M.Record = {{ original = 1 }}
local row: Structural = {{ original = 2 }}
if row then
    print(row.original)
end
print(direct.original)
return true
"#
            ),
        ];
        for (active, selection, offset) in [
            (0, "original: number?", 0),
            (1, "original = 2", 0),
            (1, "row.original", 4),
        ] {
            revision += 1;
            let cursor = texts[active].find(selection).unwrap() + offset + 1;
            let error = rename::lookup(
                &mut server,
                &mut open,
                job(&uris, &texts, revision, active, cursor),
                "updated_field".into(),
            )
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("unsupported Luau type expression"),
                "{expression} from {selection}\n{error:#}"
            );
            for (uri, text) in uris.iter().zip(&texts) {
                assert_eq!(open.sources[uri].as_ref(), text);
            }
        }
    }
    for (path, text) in paths.iter().zip(disk) {
        assert_eq!(std::fs::read_to_string(path)?, text);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_imported_record_rename_refuses_unsupported_receivers_and_constructors() -> Result<()> {
    let project = tempfile::tempdir()?;
    let paths = ["Model.luau", "Consumer.luau"].map(|name| project.path().join(name));
    let disk = [
        "--!strict\nexport type Record = { original: number? }\nreturn true\n",
        "--!strict\nreturn false\n",
    ];
    for (path, text) in paths.iter().zip(disk) {
        std::fs::write(path, text)?;
    }
    let uris = paths
        .each_ref()
        .map(|path| Url::from_file_path(path).unwrap());
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    for (index, (body, selection, message)) in [
        (
            "local row: M.Record = { original = 1 }\nrow = { original = 2 }",
            None,
            "reassigned",
        ),
        (
            "local key = 'original'\nlocal row: M.Record = { [key] = 1 }",
            None,
            "computed key",
        ),
        (
            "local row: M.Record = ({ inner = { original = 1 } }).inner",
            None,
            "initializer",
        ),
        (
            "local key = 'original'\nlocal function score(x: M.Record) return x.original end\nscore({ [key] = 1 })",
            Some(("x.original", 2)),
            "computed key",
        ),
        (
            "local key = 'original'\nlocal function make(): M.Record return { [key] = 1 } end\nlocal row = make()\nprint(row.original)",
            Some(("row.original", 4)),
            "computed key",
        ),
        (
            "local function score(x: M.Record) return x.original end\nscore = function(x) return 0 end\nscore({ original = 1 })",
            Some(("original = 1", 0)),
            "reassigned",
        ),
        (
            "local function make(): M.Record return { original = 1 } end\nfunction make() return { original = 2 } end\nlocal row = make()\nprint(row.original)",
            Some(("original = 1", 0)),
            "reassigned",
        ),
        (
            "local function make(): M.Record return { original = 1 } end\nlocal indirect = make\nlocal row = indirect()\nprint(row.original)",
            Some(("original = 1", 0)),
            "direct call",
        ),
        (
            "local function make(): M.Record return { original = 1 } end\nprint(make().original)",
            Some(("make().original", 7)),
            "direct call",
        ),
        (
            "type Other = { original: number? }\nlocal function make(): M.Record return { original = 1 } end\nlocal row: Other = make()\nprint(row.original)",
            None,
            "same type",
        ),
        (
            "local function score(x: M.Record) print(x); return x.original end\nscore({ original = 1 })",
            Some(("original = 1", 0)),
            "passed as a whole value",
        ),
        (
            "local function make(): M.Record return { original = 1 } end\nlocal row = make()\nrow = { original = 2 }\nprint(row.original)",
            Some(("row.original", 4)),
            "reassigned",
        ),
        (
            "local function make(): M.Record return { original = 1 } end\nlocal row = make()\nlocal copy = row\nprint(copy)",
            None,
            "passed as a whole value",
        ),
        (
            "local function make(): M.Record return { original = 1 } end\nlocal row = make()\nlocal marker = const\nalias = row\nprint(alias.original)",
            None,
            "passed as a whole value",
        ),
        (
            "local function score(x: M.Record) return x.original end\nlocal unknown = { original = 1 }\nscore(unknown)",
            None,
            "argument",
        ),
        (
            "local function make(): M.Record local unknown = { original = 1 }; return unknown end\nlocal row = make()\nprint(row.original)",
            None,
            "return",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let texts = [
            disk[0].to_owned(),
            format!("--!nocheck\nlocal M = require('./Model')\n{body}\nreturn true\n"),
        ];
        let (active, selection, offset) = selection
            .map(|(selection, offset)| (1, selection, offset))
            .unwrap_or((0, "original: number?", 0));
        let cursor = texts[active].find(selection).unwrap() + offset + 1;
        let error = rename::lookup(
            &mut server,
            &mut open,
            job(&uris, &texts, index as u64 + 1, active, cursor),
            "updated_field".into(),
        )
        .unwrap_err();
        assert!(error.to_string().contains(message), "{body}\n{error:#}");
        for (uri, text) in uris.iter().zip(&texts) {
            assert_eq!(open.sources[uri].as_ref(), text);
        }
        for (path, text) in paths.iter().zip(disk) {
            assert_eq!(std::fs::read_to_string(path)?, text);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_imported_record_rename_refuses_capture_and_allows_retry() -> Result<()> {
    let project = tempfile::tempdir()?;
    let paths = ["Model.luau", "Consumer.luau"].map(|name| project.path().join(name));
    let disk = [
        "--!nocheck\nexport type Record = { original: number? }\nreturn true\n",
        "--!nocheck\nreturn false\n",
    ];
    for (path, text) in paths.iter().zip(disk) {
        std::fs::write(path, text)?;
    }
    let texts = [
        disk[0].to_owned(),
        r#"--!nocheck
local M = require("./Model")
local row: M.Record = { original = 1 }
print(row.would_capture)
return row.original
"#
        .to_owned(),
    ];
    let uris = paths
        .each_ref()
        .map(|path| Url::from_file_path(path).unwrap());
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    let cursor = texts[0].find("original").unwrap() + 1;
    for (revision, name) in [(1, "would_capture"), (2, "updated_field")] {
        let result = rename::lookup(
            &mut server,
            &mut open,
            job(&uris, &texts, revision, 0, cursor),
            name.into(),
        );
        if revision == 1 {
            let error = result.unwrap_err();
            assert!(
                error.to_string().contains("changes which Luau references"),
                "{error:#}"
            );
        } else {
            let files = result?;
            assert_eq!(files.len(), 2);
            for (index, uri) in uris.iter().enumerate() {
                let file = files.iter().find(|file| file.uri == *uri).unwrap();
                let text = &texts[index];
                let source = Source::new(text);
                let at = bytes(&source, file.edits[0].range).unwrap().start;
                let draft = Draft::prepare(text, &source, at, name, &file.edits)?;
                assert_eq!(draft.text.as_ref(), text.replace("original", name));
            }
        }
        for (uri, text) in uris.iter().zip(&texts) {
            assert_eq!(open.sources[uri].as_ref(), text);
        }
        for (path, text) in paths.iter().zip(disk) {
            assert_eq!(std::fs::read_to_string(path)?, text);
        }
    }
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_imported_record_rename_never_skips_a_case_variant_import() -> Result<()> {
    let project = tempfile::tempdir()?;
    let paths =
        ["Model.luau", "Valid.luau", "WrongCase.luau"].map(|name| project.path().join(name));
    let disk = [
        "--!strict\nexport type Record = { original: number? }\nreturn true\n",
        "--!strict\nreturn true\n",
        "--!strict\nreturn false\n",
    ];
    for (path, text) in paths.iter().zip(disk) {
        std::fs::write(path, text)?;
    }
    let valid = "--!nocheck\nlocal M = require('./Model')\nlocal row: M.Record = { original = 1 }\nreturn row.original\n";
    let texts = [
        disk[0].replace("--!strict\n", "--!strict\n-- shifted exporter draft\n\n"),
        valid.to_owned(),
        valid.replace("./Model", "./model"),
    ];
    let uris = paths
        .each_ref()
        .map(|path| Url::from_file_path(path).unwrap());
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    for (revision, active) in [0, 2].into_iter().enumerate() {
        let cursor = texts[active].find("original").unwrap() + 1;
        let result = rename::lookup(
            &mut server,
            &mut open,
            job(&uris, &texts, revision as u64 + 1, active, cursor),
            "updated_field".into(),
        );
        match result {
            Err(error) => assert!(
                error.to_string().contains("Check the import path"),
                "{error:#}"
            ),
            Ok(files) => {
                assert_eq!(files.len(), texts.len());
                for (index, uri) in uris.iter().enumerate() {
                    let file = files.iter().find(|file| file.uri == *uri).unwrap();
                    let text = &texts[index];
                    let source = Source::new(text);
                    let at = bytes(&source, file.edits[0].range).unwrap().start;
                    let draft = Draft::prepare(text, &source, at, "updated_field", &file.edits)?;
                    assert_eq!(
                        draft.text.as_ref(),
                        text.replace("original", "updated_field")
                    );
                }
            }
        }
        for (uri, text) in uris.iter().zip(&texts) {
            assert_eq!(open.sources[uri].as_ref(), text);
        }
        for (path, text) in paths.iter().zip(disk) {
            assert_eq!(std::fs::read_to_string(path)?, text);
        }
    }
    Ok(())
}

fn job(uris: &[Url], texts: &[String], revision: u64, active: usize, cursor: usize) -> Job {
    Job {
        uri: uris[active].clone(),
        text: texts[active].clone(),
        revision,
        cursor: Some(cursor),
        overlays: uris
            .iter()
            .zip(texts)
            .enumerate()
            .filter(|(index, _)| *index != active)
            .map(|(_, (uri, text))| Overlay {
                uri: uri.clone(),
                text: Arc::from(text.as_str()),
            })
            .collect(),
    }
}
