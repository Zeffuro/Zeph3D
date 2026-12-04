use std::{ops::Range, sync::Arc};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::json;
use url::Url;
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

use super::{
    Language, OpenDocuments, RenameFileEdits, RenamePosition, RenameRange, RenameTextEdit, Server,
    Source, request_edits,
};
use crate::editor::script_editor::language::{
    definition, protocol::visit_semantic_spans, view::lexical::declaration_keywords,
};

mod bindings;
pub(super) mod exported_alias;
pub(super) mod imported_record;
mod record_rename;
mod type_diagnostics;
mod typed_records;

const FUNCTION: u8 = 12;
const VARIABLE: u8 = 13;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Symbol {
    kind: u8,
    range: Option<RenameRange>,
    selection_range: Option<RenameRange>,
    #[serde(default)]
    children: Vec<Symbol>,
}

#[derive(Clone, Copy)]
enum RenameKind {
    Variable,
    Member,
}

pub(super) fn check(
    server: &mut Server,
    open: &mut OpenDocuments,
    text: &Arc<str>,
    cursor: usize,
    revision: u64,
    new_name: &str,
    file: &mut RenameFileEdits,
) -> Result<()> {
    let symbols = document_symbols(server, &file.uri)?;
    let source = Source::new(text);
    let local = has_local_declaration(&symbols, text, &source, &file.edits);
    let typed =
        !local && record_rename::extend(server, open, &source, cursor, new_name, &symbols, file)?;
    let kind = if typed {
        Some(RenameKind::Member)
    } else if local {
        Some(RenameKind::Variable)
    } else {
        let bindings = bindings::scan(text, &source, &file.edits);
        match bindings.kind {
            Some(kind) => Some(kind),
            None => semantic_kind(server, &source, file, &bindings.member_names)?,
        }
    };
    let Some(kind) = kind else {
        return Ok(());
    };

    let draft = Draft::prepare(text, &source, cursor, new_name, &file.edits)?;
    zeph_luau::authoring::check_syntax(text)
        .context("Fix the Luau syntax before renaming this symbol")?;
    if matches!(kind, RenameKind::Member) && draft.old_name == "self" && server.definition_provider
    {
        ensure!(
            !definition_starts(server, &file.uri, &source, cursor)?
                .into_iter()
                .any(|start| bindings::colon_method(text, start)),
            "Luau supplies self automatically in a colon method. Use an explicit parameter to name it."
        );
    }
    if matches!(kind, RenameKind::Member) {
        ensure!(
            !has_unedited_member_reference(
                server,
                &file.uri,
                text,
                &source,
                draft.old_name,
                &draft.original_ranges
            )?,
            "The Luau server missed a reference to this field."
        );
    }
    zeph_luau::authoring::check_syntax(&draft.text).map_err(|error| {
        anyhow::anyhow!("The proposed name makes the Luau source invalid. {error}")
    })?;
    let draft_source = Source::new(&draft.text);
    let position = draft_source
        .position(draft.cursor)
        .context("Invalid position in the proposed Luau source")?;
    let original_checks = if matches!(kind, RenameKind::Member) && server.diagnostic_provider {
        Some(type_diagnostics::read(server, &file.uri, &source)?)
    } else {
        None
    };
    let active = open.active.take();
    open.change(server, &file.uri, &draft.text, revision)?;
    let verification = request_edits(server, open, &file.uri, position, draft.old_name)
        .context("Could not verify the proposed Luau rename")
        .and_then(|mut inverse| {
            if typed && let [restored] = inverse.as_mut_slice() && restored.uri == file.uri {
                let symbols = document_symbols(server, &file.uri)?;
                record_rename::extend(server, open, &draft_source, draft.cursor, draft.old_name, &symbols, restored)?;
            }
            let exact = matches!(&inverse[..], [restored]
                if restored.uri == file.uri && draft.matches(&draft_source, &restored.edits));
            match kind {
                RenameKind::Variable => ensure!(exact, "This name would change which variable a reference uses. Choose a different name."),
                RenameKind::Member => {
                    ensure!(
                        exact && !has_unedited_member_reference(server, &file.uri, &draft.text, &draft_source, new_name, &draft.ranges)?,
                        "This name would change which field a reference uses. Choose a different name."
                    );
                    if let Some(original) = original_checks.as_deref() {
                        let proposed = type_diagnostics::read(server, &file.uri, &draft_source)?;
                        type_diagnostics::verify(original, proposed, &draft.original_ranges, &draft.ranges, draft.old_name, new_name)?;
                    }
                }
            }
            Ok(())
        });
    // Hover and diagnostics may use only the last confirmed authored overlay.
    open.change(server, &file.uri, text, revision)
        .context("Could not restore the Luau source after checking the rename")?;
    open.active = active;
    verification
}

fn document_symbols(server: &mut Server, uri: &Url) -> Result<Vec<Symbol>> {
    let response = server.request(
        "textDocument/documentSymbol",
        json!({"textDocument": {"uri": uri.as_str()}}),
    )?;
    Ok(serde_json::from_value::<Option<Vec<Symbol>>>(response)
        .context("The Luau server returned invalid declarations")?
        .unwrap_or_default())
}

fn definition_starts(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    at: usize,
) -> Result<Vec<usize>> {
    let position = source
        .position(at)
        .context("Invalid Luau definition position")?;
    Ok(definition::request_locations(server, uri, position)?
        .into_iter()
        .filter_map(|location| {
            let normalized = Url::from_file_path(location.uri().to_file_path().ok()?).ok()?;
            (normalized == *uri)
                .then(|| location.start_byte(source))
                .flatten()
        })
        .collect())
}

fn has_unedited_member_reference(
    server: &mut Server,
    uri: &Url,
    text: &str,
    source: &Source<'_>,
    name: &str,
    ranges: &[Range<usize>],
) -> Result<bool> {
    if !server.definition_provider {
        return Ok(false);
    }
    let edited = |at| {
        ranges
            .binary_search_by_key(&at, |range| range.start)
            .is_ok()
    };
    let edited_declaration = |at| {
        edited(at) || (matches!(text.as_bytes().get(at), Some(b'\'' | b'"')) && edited(at + 1))
    };
    // The provider's rename can omit a write even when go-to-definition resolves the key.
    for (name_start, definition_at) in bindings::member_uses(text, name) {
        if !edited(name_start)
            && definition_starts(server, uri, source, definition_at)?
                .into_iter()
                .any(edited_declaration)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn semantic_kind(
    server: &mut Server,
    source: &Source<'_>,
    file: &RenameFileEdits,
    member_names: &[Range<usize>],
) -> Result<Option<RenameKind>> {
    if !server
        .legend
        .iter()
        .any(|kind| rename_kind(kind, true).is_some())
    {
        return Ok(None);
    }
    let response = server.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": file.uri.as_str()}}),
    )?;
    let ranges: Vec<_> = file
        .edits
        .iter()
        .filter_map(|edit| bytes(source, edit.range))
        .collect();
    let mut matched = None;
    visit_semantic_spans(source, &response, |span, kind| {
        if ranges
            .binary_search_by_key(&span.start, |range| range.start)
            .is_ok_and(|index| ranges[index] == span)
            && !matches!(matched, Some(RenameKind::Variable))
            && let Some(kind) = server.legend.get(kind).and_then(|kind| {
                rename_kind(
                    kind,
                    member_names
                        .binary_search_by_key(&span.start, |name| name.start)
                        .is_ok_and(|index| member_names[index] == span),
                )
            })
        {
            matched = Some(kind);
        }
    });
    Ok(matched)
}

fn rename_kind(token: &str, member_name: bool) -> Option<RenameKind> {
    match token {
        "parameter" => Some(RenameKind::Variable),
        "property" | "method" => Some(RenameKind::Member),
        "function" if member_name => Some(RenameKind::Member),
        _ => None,
    }
}

fn has_local_declaration(
    symbols: &[Symbol],
    text: &str,
    source: &Source<'_>,
    edits: &[RenameTextEdit],
) -> bool {
    symbols.iter().any(|symbol| {
        let matches = symbol.selection_range.is_some_and(|selection| {
            edits
                .binary_search_by_key(&selection, |edit| edit.range)
                .is_ok()
                && symbol.is_local(text, source, selection)
        });
        matches || has_local_declaration(&symbol.children, text, source, edits)
    })
}

impl Symbol {
    fn is_local(&self, text: &str, source: &Source<'_>, selection: RenameRange) -> bool {
        let Some(start) = self.range.and_then(|range| source.byte(range.start.into())) else {
            return false;
        };
        let Some(end) = source.byte(selection.start.into()) else {
            return false;
        };
        let Some(prefix) = text.get(start..end) else {
            return false;
        };
        let mut keywords = declaration_keywords(prefix);
        match self.kind {
            VARIABLE => keywords.next() != Some("export"),
            FUNCTION => {
                matches!(keywords.next(), Some("local" | "const"))
                    && keywords.next() == Some("function")
            }
            _ => false,
        }
    }
}

struct Draft<'a> {
    old_name: &'a str,
    text: Arc<str>,
    cursor: usize,
    ranges: Vec<Range<usize>>,
    original_ranges: Vec<Range<usize>>,
}

impl<'a> Draft<'a> {
    fn prepare(
        text: &'a str,
        source: &Source<'_>,
        cursor: usize,
        new_name: &str,
        edits: &[RenameTextEdit],
    ) -> Result<Self> {
        let spans = edits
            .iter()
            .map(|edit| bytes(source, edit.range).context("Invalid range in a Luau rename"))
            .collect::<Result<Vec<_>>>()?;
        let selection = spans
            .iter()
            .find(|range| range.contains(&cursor))
            .context("The Luau rename did not include the selected name")?;
        let old_name = &text[selection.clone()];
        ensure!(
            Language::valid_luau_rename_name(old_name),
            "The Luau server did not return a plain name for this rename"
        );
        let mut at = 0;
        let mut changed = String::with_capacity(text.len());
        let mut ranges = Vec::with_capacity(edits.len());
        let mut next_cursor = None;
        for (span, edit) in spans.iter().zip(edits) {
            ensure!(
                span.start >= at && text[span.clone()] == *old_name && edit.new_text == new_name,
                "The Luau server returned unexpected changes for this name"
            );
            changed.push_str(&text[at..span.start]);
            let start = changed.len();
            changed.push_str(new_name);
            ensure!(
                changed.len() <= MAX_SCRIPT_SOURCE_BYTES,
                "Renaming would exceed the script source size limit"
            );
            if span.contains(&cursor) {
                next_cursor = Some(start);
            }
            at = span.end;
            ranges.push(start..changed.len());
        }
        changed.push_str(&text[at..]);
        ensure!(
            changed.len() <= MAX_SCRIPT_SOURCE_BYTES,
            "Renaming would exceed the script source size limit"
        );
        Ok(Self {
            old_name,
            text: Arc::from(changed),
            cursor: next_cursor.context("The renamed Luau name could not be located")?,
            ranges,
            original_ranges: spans,
        })
    }

    fn matches(&self, source: &Source<'_>, edits: &[RenameTextEdit]) -> bool {
        self.ranges.len() == edits.len()
            && self.ranges.iter().zip(edits).all(|(expected, edit)| {
                edit.new_text == self.old_name
                    && bytes(source, edit.range).as_ref() == Some(expected)
            })
    }
}

fn bytes(source: &Source<'_>, range: RenameRange) -> Option<Range<usize>> {
    let start = source.byte(range.start.into())?;
    let end = source.byte(range.end.into())?;
    (start < end).then_some(start..end)
}

fn edit_range(source: &Source<'_>, span: &Range<usize>) -> Result<RenameRange> {
    let position = |byte| -> Result<_> {
        let position = source.position(byte).context("Invalid Luau name range")?;
        Ok(RenamePosition {
            line: position.line.try_into()?,
            character: position.character.try_into()?,
        })
    };
    Ok(RenameRange {
        start: position(span.start)?,
        end: position(span.end)?,
    })
}

#[cfg(test)]
mod tests;
