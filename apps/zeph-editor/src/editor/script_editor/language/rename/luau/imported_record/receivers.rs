use std::{collections::BTreeSet, ops::Range};

use anyhow::{Context, Result, bail, ensure};
use url::Url;

use super::super::{
    Language, Server, Source, definition, definition_starts, document_symbols,
    record_rename::contextual,
    typed_records::{self, Record, Token, TypedLocal},
};
use super::{Names, same_file};

pub(super) fn field_selection(tokens: &[Token<'_>], cursor: usize) -> Option<Range<usize>> {
    let index = tokens.partition_point(|token| token.span.end <= cursor);
    let token = tokens.get(index)?;
    if !token.span.contains(&cursor) {
        return None;
    }
    let before = index.checked_sub(1).map(|previous| tokens[previous].text);
    let after = tokens.get(index + 1).map(|next| next.text);
    if before == Some("[") && after == Some("]") {
        quoted_span(token).filter(|span| span.contains(&cursor))
    } else if matches!(before, Some("." | ":")) || matches!(after, Some(":" | "=")) {
        Some(token.span.clone())
    } else {
        None
    }
}

pub(super) enum SelectedType {
    Annotation(usize),
    Receiver(usize),
    Unknown,
}

enum ReceiverOrigin {
    Binding(usize),
    CallEnd(usize),
}

pub(super) fn selected_type(
    server: &mut Server,
    uri: &Url,
    text: &str,
    tokens: &[Token<'_>],
    selection: Range<usize>,
    names: Names<'_>,
) -> Result<SelectedType> {
    let locals = typed_locals(text, tokens, names);
    if let Some(local) = locals.iter().find(|local| {
        local
            .constructor
            .as_ref()
            .is_some_and(|record| record.old.contains(&selection))
    }) {
        return Ok(SelectedType::Annotation(local.annotation));
    }
    let source = Source::new(text);
    let index = tokens.partition_point(|token| token.span.end <= selection.start);
    if server.document_symbol_provider && text.contains("function") && is_table_key(tokens, index) {
        let symbols = document_symbols(server, uri)?;
        let links = contextual::linked(
            server,
            uri,
            &source,
            &symbols,
            (names.old, names.new),
            |_, position| Ok(Some(position)),
        )?;
        if let Some(link) = links
            .iter()
            .find(|link| link.constructor.old.contains(&selection))
        {
            return Ok(SelectedType::Annotation(link.alias));
        }
        let flows = contextual::imported_flows(
            server,
            uri,
            &source,
            &symbols,
            (names.old, names.new),
            None,
        )?;
        if let Some(flow) = flows.iter().find(|flow| {
            flow.constructors
                .iter()
                .any(|record| record.old.contains(&selection))
        }) {
            return Ok(SelectedType::Annotation(flow.annotation));
        }
    }
    let Some(receiver_index) = index.checked_sub(2) else {
        return Ok(SelectedType::Unknown);
    };
    if !matches!(tokens[index - 1].text, "." | ":" | "[") {
        return Ok(SelectedType::Unknown);
    }
    let receiver = &tokens[receiver_index];
    let receiver = if receiver.text == ")"
        && receiver_index >= 2
        && tokens[receiver_index - 2].text == "("
        && receiver_index.checked_sub(3).is_none_or(|before| {
            let token = tokens[before].text;
            !Language::valid_luau_rename_name(token)
                && !matches!(token, ")" | "]" | "}")
                && !token.starts_with(['\'', '"', '`', '['])
        }) {
        &tokens[receiver_index - 1]
    } else {
        receiver
    };
    if !Language::valid_luau_rename_name(receiver.text) {
        if matches!(receiver.text, ")" | "}") || receiver.text.starts_with(['\'', '"']) {
            let origin = ReceiverOrigin::CallEnd(receiver.span.end);
            if let Some(annotation) = function_receiver_type(server, uri, &source, origin, names)? {
                return Ok(SelectedType::Annotation(annotation));
            }
        }
        return Ok(SelectedType::Unknown);
    }
    if let Some(binding) = lexical_definition(server, uri, &source, receiver.span.start)? {
        let origin = originating_binding(server, uri, &source, tokens, binding)?;
        if let Some(local) = locals.iter().find(|local| local.binding == origin) {
            return Ok(SelectedType::Annotation(local.annotation));
        }
        if let Some(annotation) =
            function_receiver_type(server, uri, &source, ReceiverOrigin::Binding(origin), names)?
        {
            return Ok(SelectedType::Annotation(annotation));
        }
    }
    Ok(SelectedType::Receiver(receiver.span.start))
}

fn function_receiver_type(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    origin: ReceiverOrigin,
    names: Names<'_>,
) -> Result<Option<usize>> {
    if !server.document_symbol_provider || !source.text().contains("function") {
        return Ok(None);
    }
    let symbols = document_symbols(server, uri)?;
    let flows =
        contextual::imported_flows(server, uri, source, &symbols, (names.old, names.new), None)?;
    let mut matched = flows.iter().filter(|flow| match origin {
        ReceiverOrigin::Binding(binding) => {
            flow.bindings.contains(&binding)
                || flow
                    .annotated_bindings
                    .iter()
                    .any(|&(local, _)| local == binding)
        }
        ReceiverOrigin::CallEnd(end) => flow.result_calls.iter().any(|call| call.end == end),
    });
    let annotation = matched.next().map(|flow| flow.annotation);
    ensure!(
        matched.next().is_none(),
        "This Luau receiver has more than one contextual record type."
    );
    Ok(annotation)
}

fn is_table_key(tokens: &[Token<'_>], index: usize) -> bool {
    let tail = &tokens[index + 1..];
    let equals = matches!(tail, [next, ..] if next.text == "=")
        || matches!(tail, [close, next, ..] if close.text == "]" && next.text == "=");
    equals
        && tokens[..index].iter().enumerate().any(|(start, token)| {
            token.text == "{" && token.close.is_some_and(|len| start + len > index)
        })
}

pub(super) fn qualifier<'a>(tokens: &'a [Token<'a>], annotation: usize) -> Option<&'a Token<'a>> {
    let index = token_index(tokens, annotation)?;
    let qualifier = index
        .checked_sub(2)
        .filter(|_| tokens[index - 1].text == ".")?;
    tokens.get(qualifier)
}

pub(super) fn check_qualifier(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    tokens: &[Token<'_>],
    word: &Token<'_>,
) -> Result<()> {
    // Definition on a namespace points to the module and references retain the lexical binding.
    let references = local_references(server, uri, source, word.span.start)?;
    let declarations: Vec<_> = references
        .iter()
        .filter_map(|&at| token_index(tokens, at))
        .filter(|&at| tokens[at].text == word.text && require_binding(source.text(), tokens, at))
        .collect();
    let [binding] = declarations.as_slice() else {
        bail!(
            "The import prefix {} is shadowed or could not be resolved to a local require.",
            word.text
        );
    };
    ensure!(
        definition_starts(server, uri, source, tokens[binding + 2].span.start)?.is_empty(),
        "The require function for import prefix {} is shadowed.",
        word.text
    );
    Ok(())
}

fn require_binding(text: &str, tokens: &[Token<'_>], binding: usize) -> bool {
    let Some(index) = binding.checked_sub(1) else {
        return false;
    };
    matches!(&tokens[index..], [local, _, equals, require, open, path, close, ..]
        if equals.text == "=" && require.text == "require"
            && open.text == "(" && close.text == ")" && quoted_span(path).is_some()
            && typed_records::proven_local(text, local))
}

pub(super) fn collect(
    server: &mut Server,
    uri: &Url,
    text: &str,
    types: &[usize],
    names: Names<'_>,
) -> Result<Vec<Range<usize>>> {
    if types.is_empty() {
        return Ok(Vec::new());
    }
    let tokens = typed_records::tokens(text);
    let locals = typed_locals(text, &tokens, names);
    let source = Source::new(text);
    let mut keys = Vec::new();
    let mut pending = Vec::new();
    let function_types: Vec<_> = types
        .iter()
        .copied()
        .filter(|annotation| !locals.iter().any(|local| local.annotation == *annotation))
        .collect();
    let flows = if function_types.is_empty() || !server.document_symbol_provider {
        Vec::new()
    } else {
        let symbols = document_symbols(server, uri)?;
        contextual::imported_flows(
            server,
            uri,
            &source,
            &symbols,
            (names.old, names.new),
            Some(&function_types),
        )?
    };
    for annotation in types {
        let Some(local) = locals.iter().find(|local| local.annotation == *annotation) else {
            let flow = flows.iter().find(|flow| flow.annotation == *annotation).with_context(|| {
                format!(
                    "This exported record is used in an unsupported Luau type expression in {}.",
                    uri.path()
                )
            })?;
            ensure!(
                flow.stable,
                "Rename needs a stable local function with direct calls and known arguments and returns in {}. The function may be reassigned or used as a value.",
                uri.path()
            );
            ensure!(
                flow.annotated_bindings
                    .iter()
                    .all(|&(_, annotation)| types.contains(&annotation)),
                "A local result of this exported record must be annotated with the same type."
            );
            for record in &flow.constructors {
                collect_constructor(&mut keys, record, names)?;
            }
            pending.extend(flow.bindings.iter().copied());
            pending.extend(flow.annotated_bindings.iter().map(|&(binding, _)| binding));
            continue;
        };
        if let Some(record) = &local.constructor {
            collect_constructor(&mut keys, record, names)?;
        } else if let Some(value) = local.value {
            let origin = if let Some(binding) = lexical_definition(server, uri, &source, value)? {
                Some(originating_binding(server, uri, &source, &tokens, binding)?)
            } else {
                None
            };
            ensure!(
                origin.is_some_and(|origin| {
                    locals
                        .iter()
                        .any(|local| local.binding == origin && types.contains(&local.annotation))
                        || flows
                            .iter()
                            .any(|flow| flow.stable && flow.bindings.contains(&origin))
                }),
                "An assignment to this exported record could not be resolved to the same type."
            );
        } else {
            ensure!(
                flows.iter().any(|flow| flow.stable
                    && flow
                        .annotated_bindings
                        .contains(&(local.binding, local.annotation))),
                "Rename needs a direct table, a resolved local alias, or a verified local function result for this exported record's initializer."
            );
        }
        pending.push(local.binding);
    }

    let mut visited = BTreeSet::new();
    while let Some(binding) = pending.pop() {
        if !visited.insert(binding) {
            continue;
        }
        let uses = local_references(server, uri, &source, binding)?;
        for at in uses.into_iter().filter(|&at| at != binding) {
            let index = token_index(&tokens, at).context("Invalid Luau receiver reference")?;
            if let Some(span) = static_member(&tokens[index + 1..]) {
                if typed_records::spelling_matches(&text[span.clone()], names.old) {
                    ensure!(
                        &text[span.clone()] == names.old,
                        "This record uses an escaped field name."
                    );
                    keys.push(span);
                }
                continue;
            }
            if let Some(alias) = simple_alias(text, &tokens, index).or_else(|| {
                locals
                    .iter()
                    .find(|local| local.value == Some(at) && types.contains(&local.annotation))
                    .map(|local| local.binding)
            }) {
                pending.push(alias);
                continue;
            }
            bail!(
                "This exported record is reassigned, indexed dynamically, or passed as a whole value in {}.",
                uri.path()
            );
        }
    }
    Ok(keys)
}

fn collect_constructor(
    keys: &mut Vec<Range<usize>>,
    record: &Record,
    names: Names<'_>,
) -> Result<()> {
    ensure!(
        !record.computed_keys,
        "This exported record's constructor has a computed key."
    );
    ensure!(
        !record.conflicts,
        "A constructor already has a field named {}.",
        names.new
    );
    keys.extend(record.old.iter().cloned());
    Ok(())
}

fn typed_locals(text: &str, tokens: &[Token<'_>], names: Names<'_>) -> Vec<TypedLocal> {
    tokens
        .iter()
        .enumerate()
        .filter_map(|(index, token)| {
            matches!(token.text, "local" | "const")
                .then(|| typed_records::typed_local(text, &tokens[index..], (names.old, names.new)))
                .flatten()
        })
        .collect()
}

fn static_member(tokens: &[Token<'_>]) -> Option<Range<usize>> {
    match tokens {
        [dot, key, ..] if dot.text == "." && Language::valid_luau_rename_name(key.text) => {
            Some(key.span.clone())
        }
        [open, key, close, ..] if open.text == "[" && close.text == "]" => quoted_span(key),
        _ => None,
    }
}

fn quoted_span(token: &Token<'_>) -> Option<Range<usize>> {
    let quote = token.text.chars().next()?;
    (matches!(quote, '\'' | '"') && token.text.ends_with(quote) && token.span.len() > 2)
        .then(|| token.span.start + 1..token.span.end - 1)
}

fn simple_alias(text: &str, tokens: &[Token<'_>], receiver: usize) -> Option<usize> {
    let [local, alias, equals] = tokens.get(receiver.checked_sub(3)?..receiver)? else {
        return None;
    };
    (Language::valid_luau_rename_name(alias.text)
        && equals.text == "="
        && typed_records::indirect_value(&tokens[receiver - 1..]).is_some()
        && typed_records::proven_local(text, local))
    .then_some(alias.span.start)
}

fn originating_binding(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    tokens: &[Token<'_>],
    mut binding: usize,
) -> Result<usize> {
    while let Some(index) = token_index(tokens, binding) {
        if simple_alias(source.text(), tokens, index + 2) != Some(binding) {
            break;
        }
        let value = tokens[index + 2].span.start;
        let Some(earlier) = lexical_definition(server, uri, source, value)? else {
            break;
        };
        if earlier >= binding {
            break;
        }
        binding = earlier;
    }
    Ok(binding)
}

fn token_index(tokens: &[Token<'_>], start: usize) -> Option<usize> {
    tokens
        .binary_search_by_key(&start, |token| token.span.start)
        .ok()
}

fn lexical_definition(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    at: usize,
) -> Result<Option<usize>> {
    let starts = definition_starts(server, uri, source, at)?;
    Ok(match starts.as_slice() {
        [binding] => Some(*binding),
        _ => None,
    })
}

fn local_references(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    binding: usize,
) -> Result<Vec<usize>> {
    let position = source
        .position(binding)
        .context("Invalid Luau receiver position")?;
    let references = definition::request_references(server, uri, position)?;
    let references = references
        .iter()
        .map(|reference| {
            ensure!(
                same_file(reference, uri),
                "This Luau receiver is referenced outside its script."
            );
            reference
                .start_byte(source)
                .context("Invalid Luau receiver reference")
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        references.contains(&binding),
        "Luau could not prove the record receiver's binding."
    );
    Ok(references)
}
