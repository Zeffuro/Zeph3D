use std::{ops::Range, sync::Arc};

use anyhow::{Context, Result, ensure};
use serde_json::json;
use url::Url;

use super::{
    Draft, Language, OpenDocuments, RenameFileEdits, RenameTextEdit, Server, Source, Symbol, bytes,
    definition, document_symbols, edit_range, type_diagnostics, visit_semantic_spans,
};
use crate::editor::script_editor::language::view::lexical::syntax_spans;

#[cfg(test)]
mod tests;

struct Declaration {
    uri: Url,
    start: usize,
    name: Range<usize>,
}

struct Document {
    uri: Url,
    text: Arc<str>,
    edits: Vec<RenameTextEdit>,
}

struct Proposed<'a> {
    document: &'a Document,
    draft: Draft<'a>,
    diagnostics: Option<Vec<type_diagnostics::TypeDiagnostic>>,
}

pub(in super::super) fn lookup(
    server: &mut Server,
    open: &mut OpenDocuments,
    uri: &Url,
    text: &str,
    cursor: usize,
    revision: u64,
    new_name: &str,
) -> Result<Option<Vec<RenameFileEdits>>> {
    if !server.document_symbol_provider || !server.definition_provider {
        return Ok(None);
    }
    let Some(token) = syntax_spans(text).find(|span| span.contains(&cursor)) else {
        return Ok(None);
    };
    let old_name = &text[token.clone()];
    if !Language::valid_luau_rename_name(old_name) {
        return Ok(None);
    }

    let mut documents: Vec<_> = open
        .sources
        .iter()
        .filter(|(_, text)| text.contains(old_name) || text.contains(new_name))
        .map(|(uri, text)| Document {
            uri: uri.clone(),
            text: Arc::clone(text),
            edits: Vec::new(),
        })
        .collect();
    documents.sort_unstable_by(|a, b| a.uri.as_str().cmp(b.uri.as_str()));
    let mut declarations = Vec::new();
    for document in &documents {
        let text = &document.text;
        if text.contains("export") && text.contains(old_name) {
            let source = Source::new(text);
            declarations.extend(
                document_symbols(server, &document.uri)?
                    .into_iter()
                    .filter_map(|symbol| {
                        declaration(&document.uri, text, &source, symbol, old_name)
                    })
                    .filter_map(|(declaration, exported)| exported.then_some(declaration)),
            );
        }
    }
    if declarations.is_empty() {
        return Ok(None);
    }
    ensure!(
        server.legend.iter().any(|kind| kind == "type"),
        "The Luau server cannot identify type references"
    );

    let direct = declarations
        .iter()
        .find(|candidate| candidate.uri == *uri && candidate.name == token);
    let target = if direct.is_some() {
        direct
    } else if type_uses(server, uri, text, old_name)?.contains(&token) {
        let source = Source::new(text);
        let locations = locations(server, uri, &source, token.start)?;
        let mut matched = None;
        for candidate in &declarations {
            let text = declaration_source(&documents, candidate)?;
            if points_to(&locations, candidate, &Source::new(&text))? {
                matched = Some(candidate);
                break;
            }
        }
        matched
    } else {
        None
    };
    let Some(target) = target else {
        return Ok(None);
    };
    let target_text = declaration_source(&documents, target)?;
    let target_source = Source::new(&target_text);
    for document in &mut documents {
        if !document.text.contains(old_name) {
            continue;
        }
        let source = Source::new(&document.text);
        let uses = type_uses(server, &document.uri, &document.text, old_name)?;
        let shadows = if document.uri == target.uri {
            document.edits.push(edit(&source, &target.name, new_name)?);
            generic_uses(server, &document.uri, &document.text, old_name, &uses)?
        } else {
            Vec::new()
        };
        for span in uses {
            if shadows.contains(&span.start) {
                continue;
            }
            let locations = locations(server, &document.uri, &source, span.start)?;
            ensure!(
                !locations.is_empty()
                    || (document.uri != target.uri && !qualified(&document.text, span.start)),
                "Luau could not resolve the type reference {old_name} in {}. Fix the reference and try again.",
                document.uri.path()
            );
            if points_to(&locations, target, &target_source)? {
                document.edits.push(edit(&source, &span, new_name)?);
            }
        }
        document.edits.sort_unstable_by_key(|edit| edit.range);
        document.edits.dedup();
    }

    let selected = edit_range(&Source::new(text), &token)?;
    ensure!(
        documents
            .iter()
            .any(|file| file.uri == *uri && file.edits.iter().any(|edit| edit.range == selected)),
        "This reference is shadowed by a local type parameter"
    );

    let proposed = drafts(server, &documents, new_name)?;
    let target_draft = proposed
        .iter()
        .find(|file| file.document.uri == target.uri)
        .context("The exported Luau type declaration was omitted")?;
    let proposed_target = Declaration {
        uri: target.uri.clone(),
        start: remap(&target_draft.draft, target.start),
        name: remap(&target_draft.draft, target.name.start)
            ..remap(&target_draft.draft, target.name.end),
    };
    let active = open.active.take();
    let verified = (|| {
        for file in &proposed {
            open.change(server, &file.document.uri, &file.draft.text, revision)?;
        }
        verify(server, &documents, &proposed, &proposed_target, new_name)
    })();
    let mut restored = Ok(());
    for file in proposed {
        let result = open.change(server, &file.document.uri, &file.document.text, revision);
        restored = restored.and(result);
    }
    open.active = active;
    restored.context("Could not restore the Luau sources after checking the rename")?;
    verified?;
    Ok(Some(
        documents
            .into_iter()
            .filter(|file| !file.edits.is_empty())
            .map(|file| RenameFileEdits {
                uri: file.uri,
                edits: file.edits,
            })
            .collect(),
    ))
}

fn declaration(
    uri: &Url,
    text: &str,
    source: &Source<'_>,
    symbol: Symbol,
    name: &str,
) -> Option<(Declaration, bool)> {
    let range = bytes(source, symbol.range?)?;
    let selection = bytes(source, symbol.selection_range?)?;
    if text.get(selection.clone())? != name {
        return None;
    }
    let prefix = text.get(range.start..selection.start)?;
    let mut keywords = syntax_spans(prefix).map(|span| &prefix[span]).peekable();
    let exported = keywords.next_if_eq(&"export").is_some();
    if keywords.next() != Some("type") {
        return None;
    }
    let _ = keywords.next_if_eq(&"function");
    keywords.next().is_none().then(|| {
        (
            Declaration {
                uri: uri.clone(),
                start: range.start,
                name: selection,
            },
            exported,
        )
    })
}

fn declaration_source(documents: &[Document], target: &Declaration) -> Result<Arc<str>> {
    documents
        .iter()
        .find(|file| file.uri == target.uri)
        .map(|file| Arc::clone(&file.text))
        .context("Missing the exported Luau type source")
}

pub(super) fn type_uses(
    server: &mut Server,
    uri: &Url,
    text: &str,
    name: &str,
) -> Result<Vec<Range<usize>>> {
    let response = server.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": uri.as_str()}}),
    )?;
    ensure!(
        response
            .get("data")
            .is_some_and(serde_json::Value::is_array),
        "Luau could not identify type references in this source"
    );
    let mut spans = Vec::new();
    let mut qualifiers = Vec::new();
    visit_semantic_spans(&Source::new(text), &response, |span, kind| {
        match server.legend.get(kind).map(String::as_str) {
            Some("type") if text.get(span.clone()) == Some(name) => spans.push(span),
            Some("namespace") => qualifiers.push(span),
            _ => {}
        }
    });
    if !qualifiers.is_empty() {
        // The provider can start the name span at the dot when a qualifier has whitespace.
        let tokens: Vec<_> = syntax_spans(text).collect();
        for window in tokens.windows(3) {
            let [qualifier, dot, name_span] = window else {
                continue;
            };
            if &text[dot.clone()] == "."
                && &text[name_span.clone()] == name
                && qualifiers
                    .binary_search_by_key(&qualifier.start, |span| span.start)
                    .is_ok_and(|index| &qualifiers[index] == qualifier)
            {
                spans.push(name_span.clone());
            }
        }
        spans.sort_unstable_by_key(|span| span.start);
        spans.dedup();
    }
    Ok(spans)
}

fn qualified(text: &str, start: usize) -> bool {
    syntax_spans(&text[..start])
        .last()
        .is_some_and(|span| &text[span] == ".")
}

pub(super) fn locations(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    at: usize,
) -> Result<Vec<definition::Location>> {
    definition::request_locations(
        server,
        uri,
        source
            .position(at)
            .context("Invalid Luau type reference position")?,
    )
}

fn points_to(
    locations: &[definition::Location],
    target: &Declaration,
    source: &Source<'_>,
) -> Result<bool> {
    let matches = locations.iter().any(|location| {
        same_file(location, &target.uri)
            && location
                .start_byte(source)
                .is_some_and(|start| start == target.start || start == target.name.start)
    });
    ensure!(
        !matches || locations.len() == 1,
        "This reference has more than one Luau type definition"
    );
    Ok(matches)
}

pub(super) fn same_file(location: &definition::Location, uri: &Url) -> bool {
    location
        .uri()
        .to_file_path()
        .ok()
        .and_then(|path| Url::from_file_path(path).ok())
        .as_ref()
        == Some(uri)
}

pub(super) fn generic_uses(
    server: &mut Server,
    uri: &Url,
    text: &str,
    name: &str,
    uses: &[Range<usize>],
) -> Result<Vec<usize>> {
    if !text.contains('<') {
        return Ok(Vec::new());
    }
    let source = Source::new(text);
    let tokens: Vec<_> = syntax_spans(text).collect();
    let mut shadowed = Vec::new();
    // Definition can report the module alias for a use bound to a local generic parameter.
    for window in tokens.windows(3) {
        let [left, binder, right] = window else {
            continue;
        };
        if !matches!(&text[left.clone()], "<" | ",")
            || &text[binder.clone()] != name
            || !matches!(&text[right.clone()], "," | ">" | "." | "=")
            || uses.contains(binder)
        {
            continue;
        }
        let position = source
            .position(binder.start)
            .context("Invalid Luau type parameter position")?;
        let references = definition::request_references(server, uri, position)?;
        let starts: Vec<_> = references
            .iter()
            .filter(|location| same_file(location, uri))
            .filter_map(|location| location.start_byte(&source))
            .collect();
        if starts.contains(&binder.start) {
            shadowed.extend(starts);
        }
    }
    Ok(shadowed)
}

fn edit(source: &Source<'_>, span: &Range<usize>, name: &str) -> Result<RenameTextEdit> {
    Ok(RenameTextEdit {
        range: edit_range(source, span)?,
        new_text: name.into(),
    })
}

fn drafts<'a>(
    server: &mut Server,
    documents: &'a [Document],
    new_name: &str,
) -> Result<Vec<Proposed<'a>>> {
    documents
        .iter()
        .filter(|file| !file.edits.is_empty())
        .map(|document| {
            let source = Source::new(&document.text);
            let first =
                bytes(&source, document.edits[0].range).context("Invalid Luau type edit")?;
            let draft = Draft::prepare(
                &document.text,
                &source,
                first.start,
                new_name,
                &document.edits,
            )?;
            zeph_luau::authoring::check_syntax(&document.text)
                .context("Fix the Luau syntax before renaming this type")?;
            zeph_luau::authoring::check_syntax(&draft.text).map_err(|error| {
                anyhow::anyhow!("The proposed name makes the Luau source invalid. {error}")
            })?;
            let diagnostics = server
                .diagnostic_provider
                .then(|| type_diagnostics::read(server, &document.uri, &source))
                .transpose()?;
            Ok(Proposed {
                document,
                draft,
                diagnostics,
            })
        })
        .collect()
}

fn verify(
    server: &mut Server,
    documents: &[Document],
    proposed: &[Proposed<'_>],
    target: &Declaration,
    name: &str,
) -> Result<()> {
    let target_text = proposed
        .iter()
        .find(|file| file.document.uri == target.uri)
        .context("Missing the proposed Luau type declaration")?
        .draft
        .text
        .as_ref();
    let target_source = Source::new(target_text);
    let matching: Vec<_> = document_symbols(server, &target.uri)?
        .into_iter()
        .filter_map(|symbol| declaration(&target.uri, target_text, &target_source, symbol, name))
        .collect();
    let unchecked = !server.diagnostic_provider
        || target_text.lines().any(|line| {
            line.trim_start()
                .strip_prefix("--!")
                .is_some_and(|flag| flag.trim() == "nocheck")
        });
    let exported: Vec<_> = matching.iter().filter(|(_, exported)| *exported).collect();
    ensure!(
        matches!(&exported[..], [(declaration, _)] if declaration.name == target.name)
            && (!unchecked || matching.len() == 1),
        "The module already declares a Luau type named {name}. Choose a different name."
    );
    for document in documents {
        let draft = proposed
            .iter()
            .find(|file| file.document.uri == document.uri);
        let text = draft.map_or(document.text.as_ref(), |file| file.draft.text.as_ref());
        let source = Source::new(text);
        let expected = draft
            .map(|file| file.draft.ranges.as_slice())
            .unwrap_or_default();
        let mut found = Vec::new();
        if text.contains(name) {
            let uses = type_uses(server, &document.uri, text, name)?;
            if document.uri == target.uri {
                let shadows = generic_uses(server, &document.uri, text, name, &uses)?;
                ensure!(
                    !expected.iter().any(|span| shadows.contains(&span.start)),
                    "This name would be captured by a local Luau type parameter. Choose a different name."
                );
            }
            for span in uses {
                let locations = locations(server, &document.uri, &source, span.start)?;
                if points_to(&locations, target, &target_source)? {
                    found.push(span);
                }
            }
        }
        if document.uri == target.uri {
            found.push(target.name.clone());
        }
        found.sort_unstable_by_key(|span| span.start);
        found.dedup();
        ensure!(
            found == expected,
            "This name would change which Luau type a reference uses. Choose a different name."
        );
        if let Some(file) = draft
            && let Some(original) = &file.diagnostics
        {
            let updated = type_diagnostics::read(server, &document.uri, &source)?;
            type_diagnostics::verify(
                original,
                updated,
                &file.draft.original_ranges,
                &file.draft.ranges,
                file.draft.old_name,
                name,
            )?;
        }
    }
    Ok(())
}

fn remap(draft: &Draft<'_>, offset: usize) -> usize {
    type_diagnostics::remap(offset, &draft.original_ranges, &draft.ranges)
}
