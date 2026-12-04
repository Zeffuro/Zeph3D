use crate::editor::script_editor::language::{Job, rename::lookup, transport::find_executable};
use std::sync::atomic::AtomicBool;
use url::Url;

use super::*;

#[test]
fn luau_inverse_must_cover_the_exact_renamed_ranges() -> Result<()> {
    let text = "local stride = 2\r\nlocal label = \"🚀\"; return stride, pace, label";
    let edit = |line, start, end, new_text: &str| RenameTextEdit {
        range: RenameRange {
            start: super::super::RenamePosition {
                line,
                character: start,
            },
            end: super::super::RenamePosition {
                line,
                character: end,
            },
        },
        new_text: new_text.into(),
    };
    let source = Source::new(text);
    let forward = [edit(0, 6, 12, "pace"), edit(1, 27, 33, "pace")];
    let draft = Draft::prepare(
        text,
        &source,
        text.rfind("stride").unwrap() + 1,
        "pace",
        &forward,
    )?;
    let source = Source::new(&draft.text);
    let first = edit(0, 6, 10, "stride");
    let second = edit(1, 27, 31, "stride");
    let untouched = edit(1, 33, 37, "stride");
    assert!(!draft.matches(&source, &[first, untouched]));
    assert!(draft.matches(&source, &[edit(0, 6, 10, "stride"), second]));
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_local_rename_rejects_rebinding_and_restores_the_original_overlay() -> Result<()> {
    let project = tempfile::tempdir()?;
    let uri = Url::from_file_path(project.path().join("rename.luau")).unwrap();
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    assert!(server.document_symbol_provider);
    let mut open = OpenDocuments::default();
    let mut revision = 0;
    for (text, new_name, message) in [
        (
            "local result = 5\nlocal original = 2\nreturn original + result\n",
            "result",
            Some("which variable"),
        ),
        (
            "local original = 2\nlocal function use(value: number) return original + value end\nreturn use(5)\n",
            "value",
            Some("which variable"),
        ),
        (
            "local original = 2\nreturn original + math.floor(5.5)\n",
            "math",
            Some("which variable"),
        ),
        (
            "local original = 2\ntype function Foo() return types.number end\nreturn original\n",
            "types",
            Some("makes the Luau source invalid"),
        ),
        (
            "local function original() return 2 end\nlocal value = 5\nreturn original() + value\n",
            "value",
            Some("which variable"),
        ),
        (
            "@native const function original() return 2 end\nlocal value = 5\nreturn original() + value\n",
            "value",
            Some("which variable"),
        ),
        (
            "local result = 5\nconst export, original = 0, 2\nreturn original + result\n",
            "result",
            Some("which variable"),
        ),
        (
            "local value = 5\nlocal original = value + 1\nreturn original\n",
            "value",
            None,
        ),
        (
            "local function use(original: number) return original + 2 end\nreturn use(5)\n",
            "value",
            None,
        ),
        (
            "return function(original: number) local value = 5; return original + value end\n",
            "value",
            Some("which variable"),
        ),
        (
            "return function(original: () -> number) local value = 5; return original() + value end\n",
            "value",
            Some("which variable"),
        ),
        (
            "local item = { original = 2, price = 3 }\nreturn item.original + item.price\n",
            "value",
            None,
        ),
        (
            "local item = { original = 2, price = 3 }\nreturn item.original + item.price\n",
            "price",
            Some("which field"),
        ),
        (
            "local item = { ['original'] = 2, price = 3 }\nreturn item['original'] + item.price\n",
            "price",
            Some("which field"),
        ),
        (
            "local item = { original = function() return 2 end, price = function() return 3 end }\nreturn item.original() + item.price()\n",
            "price",
            Some("which field"),
        ),
        (
            "local item = { original = 2 }\nlocal other = { price = 3 }\nreturn item.original + other.price\n",
            "price",
            None,
        ),
        (
            "local item = { original = 2 }\nitem.price = 3\nreturn item.original\n",
            "price",
            Some("which field"),
        ),
        (
            "local item = { ['original'] = 2 }\nlocal other = item\nother['price'] = 3\nreturn item.original\n",
            "price",
            Some("which field"),
        ),
        (
            "local item = { original = 2 }\nlocal other = {}\nother['price'] = 3\nreturn item.original\n",
            "price",
            None,
        ),
        (
            "local original = 2\r\nlocal label = \"🚀\"; return original, label\r\n",
            "larger",
            None,
        ),
    ] {
        revision += 1;
        let job = || Job {
            uri: uri.clone(),
            text: text.into(),
            revision,
            cursor: Some(text.rfind("original").unwrap() + 1),
            overlays: Vec::new(),
        };
        let result = lookup(&mut server, &mut open, job(), new_name.into());
        if let Some(message) = message {
            assert!(result.unwrap_err().to_string().contains(message), "{text}");
        } else {
            assert_eq!(result?.len(), 1);
        }
        assert_eq!(open.sources[&uri].as_ref(), text);
        let safe = lookup(&mut server, &mut open, job(), "fresh_name".into())?;
        assert_eq!(safe.len(), 1);
        assert_eq!(safe[0].edits.len(), 2);
        assert_eq!(open.sources[&uri].as_ref(), text);
    }

    for (text, old_name, select_declaration, expected, edit_count) in [
        (
            "local value = 7\nfor original = 1, 3 do\n    print(original + value)\nend\n",
            "original",
            true,
            Err("which variable"),
            2,
        ),
        (
            "for original = 1, 3 do\n    for value = 1, 2 do\n        print(original + value)\n    end\nend\n",
            "original",
            false,
            Err("which variable"),
            2,
        ),
        (
            "local value = 3\nfor original = 1, value do\n    print(original)\nend\n",
            "original",
            false,
            Ok("local value = 3\nfor value = 1, value do\n    print(value)\nend\n"),
            2,
        ),
        (
            "type Box<T> = T\ntype Pair<A, B> = B\nlocal value = 'outer'\nfor index: Pair<Box<number>, number>, original: Box<string> in {'item'} do\n    print(index, original, value)\nend\n",
            "original",
            true,
            Err("which variable"),
            2,
        ),
        (
            "local value = {'item'}\nfor index, original in value do\n    print(index, original)\nend\n",
            "original",
            false,
            Ok(
                "local value = {'item'}\nfor index, value in value do\n    print(index, value)\nend\n",
            ),
            2,
        ),
        (
            "local value = 5\nreturn function(self: number) return self + value end\n",
            "self",
            true,
            Err("which variable"),
            2,
        ),
        (
            "local item = { self = 2, price = 3 }\nreturn item.self + item.price\n",
            "self",
            false,
            Ok("local item = { value = 2, price = 3 }\nreturn item.value + item.price\n"),
            2,
        ),
        (
            "local item = { original = function() return 2 end, value = function() return 3 end }\nreturn item\n",
            "original",
            true,
            Err("which field"),
            1,
        ),
    ] {
        revision += 1;
        let cursor = if select_declaration {
            text.find(old_name)
        } else {
            text.rfind(old_name)
        }
        .unwrap()
            + 1;
        let job = || Job {
            uri: uri.clone(),
            text: text.into(),
            revision,
            cursor: Some(cursor),
            overlays: Vec::new(),
        };
        let result = lookup(&mut server, &mut open, job(), "value".into());
        match expected {
            Err(message) => {
                assert!(result.unwrap_err().to_string().contains(message), "{text}");
            }
            Ok(expected) => {
                let preview = result?;
                assert_eq!(preview.len(), 1, "{text}");
                let draft =
                    Draft::prepare(text, &Source::new(text), cursor, "value", &preview[0].edits)?;
                assert_eq!(draft.text.as_ref(), expected, "{text}");
            }
        }
        assert_eq!(open.sources[&uri].as_ref(), text);
        let fresh = lookup(&mut server, &mut open, job(), "fresh_name".into())?;
        assert_eq!(fresh.len(), 1, "{text}");
        assert_eq!(fresh[0].edits.len(), edit_count, "{text}");
        assert_eq!(open.sources[&uri].as_ref(), text);
    }
    for (text, cursor, blocked) in [
        (
            "local item = {}\nfunction item:read() return self, self end\nreturn item\n",
            "self end",
            true,
        ),
        (
            "local item = {child = {}}\n@[deprecated({reason = \"use [other]\"}), native]\nfunction item.child:read()\n    return function() return self end\nend\nreturn item\n",
            "self end",
            true,
        ),
        (
            "local item = {}\n@native\nfunction item:read() local self = self; return self end\nreturn item\n",
            "self;",
            true,
        ),
        (
            "local item = {}\n@native\nfunction item:read() local self = self; return self end\nreturn item\n",
            "self end",
            false,
        ),
        (
            "local item = {}\nfunction item:read(self) return self end\nreturn item\n",
            "self end",
            false,
        ),
    ] {
        revision += 1;
        let job = Job {
            uri: uri.clone(),
            text: text.into(),
            revision,
            cursor: Some(text.find(cursor).unwrap() + 1),
            overlays: Vec::new(),
        };
        let result = lookup(&mut server, &mut open, job, "receiver".into());
        if blocked {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("self automatically"),
                "{text}"
            );
        } else {
            let edits = result?;
            assert_eq!(edits[0].edits.len(), 2, "{text}");
        }
        assert_eq!(open.sources[&uri].as_ref(), text);
    }
    for (text, message) in [
        (
            "local item = { original = 2 }\nitem.original = 3\nreturn item.original\n",
            "missed a reference",
        ),
        (
            "local item = { [ [[original]] ] = 2 }\nreturn item.original\n",
            "unexpected changes",
        ),
    ] {
        revision += 1;
        let job = Job {
            uri: uri.clone(),
            text: text.into(),
            revision,
            cursor: Some(text.rfind("original").unwrap() + 1),
            overlays: Vec::new(),
        };
        let error = lookup(&mut server, &mut open, job, "field".into()).unwrap_err();
        assert!(error.to_string().contains(message), "{error:#}");
        assert_eq!(open.sources[&uri].as_ref(), text);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_typed_record_rename_connects_declaration_constructors_and_reads() -> Result<()> {
    let project = tempfile::tempdir()?;
    let uri = Url::from_file_path(project.path().join("record.luau")).unwrap();
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    let mut revision = 0;
    let text = "--!strict\ntype Record = { original: number }\nlocal one: Record = { original = 2 }\nlocal two: Record = { ['original'] = 3 }\nreturn one.original + two['original']\n";
    for (at, _) in text.match_indices("original") {
        revision += 1;
        let job = Job {
            uri: uri.clone(),
            text: text.into(),
            revision,
            cursor: Some(at + 1),
            overlays: Vec::new(),
        };
        let files = lookup(&mut server, &mut open, job, "updated".into())
            .with_context(|| format!("Direct record at byte {at}"))?;
        let [file] = files.as_slice() else {
            panic!("Typed record rename must stay in the script");
        };
        let draft = Draft::prepare(text, &Source::new(text), at + 1, "updated", &file.edits)?;
        assert_eq!(draft.text.as_ref(), text.replace("original", "updated"));
        assert_eq!(open.sources[&uri].as_ref(), text);
    }

    let scope = "--!strict\ntype Record<T> = { original: T }\nlocal outer: Record<number> = { original = 2 }\ndo\n    type Record = { original: string }\n    local inner: Record = { original = 'different' }\n    print(inner.original)\nend\nreturn outer.original\n";
    let expected = scope
        .replacen("original", "updated", 2)
        .replace("return outer.original", "return outer.updated");
    for at in [
        scope.find("original").unwrap(),
        scope.rfind("original").unwrap(),
    ] {
        revision += 1;
        let job = Job {
            uri: uri.clone(),
            text: scope.into(),
            revision,
            cursor: Some(at + 1),
            overlays: Vec::new(),
        };
        let files = lookup(&mut server, &mut open, job, "updated".into())
            .with_context(|| format!("Generic record at byte {at}"))?;
        let draft = Draft::prepare(
            scope,
            &Source::new(scope),
            at + 1,
            "updated",
            &files[0].edits,
        )?;
        assert_eq!(draft.text.as_ref(), expected);
        assert_eq!(open.sources[&uri].as_ref(), scope);
    }

    for text in [
        "--!strict\ntype Record = { original: number? }\nlocal item: Record = ({ original = 2 })\nreturn item.original\n",
        "--!strict\ntype Record = { original: number? }\nlocal source = { original = 2 }\nlocal item: Record = source\nreturn item.original, source.original\n",
        "--!strict\ntype Record = { original: number }\nlocal item: Record = {}\nreturn item.original\n",
        "--!strict\ntype Record = { original: number, missing: boolean }\nlocal function use(item: Record) return item.original end\nreturn use({ original = 2 })\n",
    ] {
        for (at, _) in text.match_indices("original") {
            revision += 1;
            let job = Job {
                uri: uri.clone(),
                text: text.into(),
                revision,
                cursor: Some(at + 1),
                overlays: Vec::new(),
            };
            let files = lookup(&mut server, &mut open, job, "updated".into())
                .with_context(|| format!("Record at byte {at} in {text}"))?;
            let draft =
                Draft::prepare(text, &Source::new(text), at + 1, "updated", &files[0].edits)?;
            assert_eq!(draft.text.as_ref(), text.replace("original", "updated"));
            assert_eq!(open.sources[&uri].as_ref(), text);
        }
    }

    for (broken, message) in [
        (
            "--!strict\ntype Record = { original: number, updated: number }\nreturn true\n",
            "already has a field",
        ),
        (
            "--!strict\ntype Record = { original: number }\nlocal function use<T>(item: Record, extra: T) return item.original, extra end\nreturn use({ original = 2 }, true)\n",
            "introduces a Luau diagnostic",
        ),
        (
            "--!strict\ntype Record = { original: number? }\ntype Other = { original: number? }\nlocal base = { original = 2 }\nlocal first: Record = base\nlocal second: Other = base\nreturn first.original, second.original\n",
            "supplies more than one typed record",
        ),
    ] {
        revision += 1;
        let job = Job {
            uri: uri.clone(),
            text: broken.into(),
            revision,
            cursor: Some(broken.find("original").unwrap() + 1),
            overlays: Vec::new(),
        };
        let error = lookup(&mut server, &mut open, job, "updated".into()).unwrap_err();
        assert!(error.to_string().contains(message), "{error:#}");
        assert_eq!(open.sources[&uri].as_ref(), broken);
    }
    Ok(())
}

#[test]
#[ignore = "requires a local luau-lsp executable"]
fn luau_typed_record_rename_connects_direct_call_arguments_and_returns() -> Result<()> {
    let project = tempfile::tempdir()?;
    let uri = Url::from_file_path(project.path().join("contextual.luau")).unwrap();
    let mut server = Server::start(
        &find_executable()?,
        project.path(),
        Arc::new(AtomicBool::new(false)),
    )?;
    let mut open = OpenDocuments::default();
    let mut revision = 0;
    let template = r#"--!strict
type Record = { __field_: number?, reserved: number }
type Similar = { original: number?, reserved: number }
type Pair<A, B> = { left: A, right: B }

local function score(pair: Pair<number, number>, other: Similar, item: Record): number
    return pair.left + (other.original or 0) + (item.__field_ or 0)
end
local function build(flag: boolean): Record
    local inspect = function(): Similar
        if flag then
            return { original = 90, reserved = 0 }
        end
        return { original = 91, reserved = 0 }
    end
    print(inspect().original)
    if flag then
        return { __field_ = 3, reserved = 0 }
    end
    return { ['__field_'] = 4, reserved = 0 }
end
local function buildSimilar(): Similar
    return { original = 5, reserved = 0 }
end
do
    local function score(item: Similar): number
        return item.original or 0
    end
    print(score({ original = 6, reserved = 0 }))
end

local first = score({ left = 0, right = 0 } :: Pair<number, number>, { original = 1, reserved = 0 }, { __field_ = 2, reserved = 0 })
local second = score({ left = 0, right = 0 }, { original = 7, reserved = 0 }, { ['__field_'] = 8, reserved = 0 })
return first + second, build(true), buildSimilar()
"#;
    let text = template.replace("__field_", "original");
    let expected = template.replace("__field_", "updated_name");
    let mut rename = |text: &str, cursor, name: &str| {
        revision += 1;
        let job = Job {
            uri: uri.clone(),
            text: text.into(),
            revision,
            cursor: Some(cursor),
            overlays: Vec::new(),
        };
        let result = lookup(&mut server, &mut open, job, name.into());
        assert_eq!(open.sources[&uri].as_ref(), text);
        result
    };
    for (at, _) in template.match_indices("__field_") {
        let cursor = at + 1;
        let files = rename(&text, cursor, "updated_name")
            .with_context(|| format!("Contextual record at byte {at}"))?;
        let [file] = files.as_slice() else {
            panic!("Contextual record rename must stay in the script");
        };
        let draft = Draft::prepare(
            &text,
            &Source::new(&text),
            cursor,
            "updated_name",
            &file.edits,
        )?;
        assert_eq!(draft.text.as_ref(), expected, "at byte {at}");

        let inverse = rename(&draft.text, draft.cursor + 1, "original")
            .with_context(|| format!("Inverse contextual record at byte {at}"))?;
        let [file] = inverse.as_slice() else {
            panic!("Inverse contextual record rename must stay in the script");
        };
        assert!(draft.matches(&Source::new(&draft.text), &file.edits));
    }

    let at = text.find("original = 2").unwrap();
    let error = rename(&text, at + 1, "reserved").unwrap_err();
    assert!(
        error.to_string().contains("already has a field"),
        "{error:#}"
    );

    let reassigned = r#"--!strict
type First = { original: number? }
type Second = { original: number? }
local function take(x: First)
    print(x.original)
end
local function another(x: Second)
    print(x.original)
end
take = another
take({ original = 4 })"#;
    let at = reassigned.find("original").unwrap() + 1;
    let error = rename(reassigned, at, "changed").unwrap_err();
    assert!(error.to_string().contains("reassigned"), "{error:#}");
    Ok(())
}
