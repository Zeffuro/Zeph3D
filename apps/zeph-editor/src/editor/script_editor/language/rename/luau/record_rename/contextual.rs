use std::ops::Range;

use anyhow::{Context, Result};
use url::Url;

use super::super::typed_records::{
    Record, Token, after_angles, literal, literal_end, named_type, tokens,
};
use super::super::{FUNCTION, Language, Server, Source, Symbol, bytes, definition};

mod imported;
pub(in super::super) use imported::imported_flows;

pub(in super::super) struct Link {
    pub(in super::super) constructor: Record,
    pub(in super::super) alias: usize,
    pub(in super::super) stable: bool,
}

struct Signature {
    name: usize,
    parameters: Vec<Parameter>,
    result: Option<(usize, Range<usize>)>,
}

struct Parameter {
    binding: usize,
    annotation: Option<usize>,
}

pub(in super::super) fn linked(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    symbols: &[Symbol],
    names: (&str, &str),
    mut resolve: impl FnMut(&mut Server, usize) -> Result<Option<usize>>,
) -> Result<Vec<Link>> {
    let text = source.text();
    if !server.definition_provider || !text.contains("function") || !text.contains('{') {
        return Ok(Vec::new());
    }
    let tokens = tokens(text);
    let mut signatures = Vec::new();
    collect_signatures(symbols, source, &tokens, &mut signatures);
    let mut links = Vec::new();
    for signature in signatures {
        if let Some((annotation, body)) = signature.result {
            let constructors = returned_tables(text, &tokens[body], names);
            if !constructors.is_empty()
                && let Some(alias) = resolve(server, annotation)?
            {
                links.extend(constructors.into_iter().map(|constructor| Link {
                    constructor,
                    alias,
                    stable: true,
                }));
            }
        }

        let parameters = signature
            .parameters
            .iter()
            .map(|parameter| match parameter.annotation {
                Some(at) => resolve(server, at),
                None => Ok(None),
            })
            .collect::<Result<Vec<_>>>()?;
        if parameters.iter().all(Option::is_none) {
            continue;
        }
        let position = source
            .position(signature.name)
            .context("Invalid Luau function name")?;
        let references = definition::request_references(server, uri, position)?;
        let mut stable = true;
        let mut declaration = false;
        let mut calls = Vec::new();
        for reference in references {
            let Some(at) = same_file(reference, uri, source) else {
                stable = false;
                continue;
            };
            if at == signature.name {
                declaration = true;
                continue;
            }
            let Some(index) = token_at(&tokens, at) else {
                stable = false;
                continue;
            };
            if let Some((arguments, _)) = arguments(text, &tokens[index + 1..]) {
                for (argument, alias) in arguments.into_iter().zip(&parameters) {
                    if let Some(alias) = *alias
                        && let Some(constructor) = literal(text, argument, names.0, names.1)
                    {
                        calls.push((constructor, alias));
                    }
                }
            } else {
                stable = false;
            }
        }
        links.extend(calls.into_iter().map(|(constructor, alias)| Link {
            constructor,
            alias,
            stable: stable && declaration,
        }));
    }
    Ok(links)
}

fn same_file(location: definition::Location, uri: &Url, source: &Source<'_>) -> Option<usize> {
    let normalized = Url::from_file_path(location.uri().to_file_path().ok()?).ok()?;
    (normalized == *uri)
        .then(|| location.start_byte(source))
        .flatten()
}

fn token_at(tokens: &[Token<'_>], byte: usize) -> Option<usize> {
    tokens
        .binary_search_by_key(&byte, |token| token.span.start)
        .ok()
}

fn collect_signatures(
    symbols: &[Symbol],
    source: &Source<'_>,
    tokens: &[Token<'_>],
    signatures: &mut Vec<Signature>,
) {
    for symbol in symbols {
        if symbol.kind == FUNCTION
            && let Some(signature) = signature(symbol, source, tokens)
        {
            signatures.push(signature);
        }
        collect_signatures(&symbol.children, source, tokens, signatures);
    }
}

fn signature(symbol: &Symbol, source: &Source<'_>, tokens: &[Token<'_>]) -> Option<Signature> {
    let name = bytes(source, symbol.selection_range?)?;
    let index = token_at(tokens, name.start)?;
    let [local, function] = tokens.get(index.checked_sub(2)?..index)? else {
        return None;
    };
    if !matches!(local.text, "local" | "const") || function.text != "function" {
        return None;
    }
    let open = tokens.get(index + 1)?;
    if open.text != "(" {
        return None;
    }
    let close = index + 1 + open.close?;
    let parameters = parameters(&tokens[index + 2..close])?;
    let bound = source.byte(symbol.range?.end.into())?;
    let end = tokens.partition_point(|token| token.span.start < bound);
    let tail = tokens.get(close + 1..end)?;
    let result = annotated_type(tail).and_then(|(annotation, consumed)| {
        let next = tail.get(consumed)?;
        (!matches!(next.text, "." | "<" | "?" | "|" | "&" | "-" | ","))
            .then_some((annotation, close + 1 + consumed..end))
    });
    Some(Signature {
        name: name.start,
        parameters,
        result,
    })
}

fn annotated_type(tokens: &[Token<'_>]) -> Option<(usize, usize)> {
    let [colon, tail @ ..] = tokens else {
        return None;
    };
    if colon.text != ":" {
        return None;
    }
    let (at, mut consumed) = named_type(tail)?;
    if tail.get(consumed).is_some_and(|token| token.text == "<") {
        consumed = after_angles(tail, consumed)?;
    }
    Some((at, consumed + 1))
}

fn parameters(tokens: &[Token<'_>]) -> Option<Vec<Parameter>> {
    let mut parameters = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index <= tokens.len() && start < tokens.len() {
        match tokens.get(index) {
            Some(token) if token.text == "<" => index = after_angles(tokens, index)?,
            Some(token) if token.text != "," => index += token.close.unwrap_or(0) + 1,
            _ => {
                let [binding, rest @ ..] = &tokens[start..index] else {
                    return None;
                };
                if !Language::valid_luau_rename_name(binding.text) {
                    return None;
                }
                parameters.push(Parameter {
                    binding: binding.span.start,
                    annotation: annotated_type(rest)
                        .and_then(|(at, consumed)| (consumed == rest.len()).then_some(at)),
                });
                index += 1;
                start = index;
            }
        }
    }
    Some(parameters)
}

fn arguments<'a>(text: &str, tokens: &'a [Token<'a>]) -> Option<(Vec<&'a [Token<'a>]>, usize)> {
    let open = tokens.first()?;
    if open.text == "{" {
        let end = open.close? + 1;
        return Some((vec![tokens.get(..end)?], end));
    }
    if open.text.starts_with(['\'', '"']) {
        return Some((vec![&tokens[..1]], 1));
    }
    if open.text != "(" {
        return None;
    }
    let close = open.close?;
    let body = tokens.get(1..close)?;
    let mut arguments = Vec::new();
    let mut start = 0;
    let mut index = 0;
    let mut angles = false;
    while let Some(token) = body.get(index) {
        match token.text {
            "," => {
                // A Luau type assertion can contain angle-bracketed commas.
                if angles && !is_argument(text, &body[start..index]) {
                    index += 1;
                    continue;
                }
                arguments.push(&body[start..index]);
                index += 1;
                start = index;
                angles = false;
            }
            "<" => {
                angles = true;
                index += 1;
            }
            "function" => index = nested_function_end(text, body, index)?,
            _ => index += token.close.unwrap_or(0) + 1,
        }
    }
    if start < body.len() {
        arguments.push(&body[start..]);
    }
    Some((arguments, close + 1))
}

fn is_argument(text: &str, tokens: &[Token<'_>]) -> bool {
    let Some((first, last)) = tokens.first().zip(tokens.last()) else {
        return false;
    };
    let code = format!("return f({})", &text[first.span.start..last.span.end]);
    zeph_luau::authoring::check_syntax(&code).is_ok()
}

fn returned_tables(text: &str, tokens: &[Token<'_>], names: (&str, &str)) -> Vec<Record> {
    let mut records = Vec::new();
    visit_returns(text, tokens, |values| {
        if let Some(end) = literal_end(values)
            && return_ends(values, end)
            && let Some(record) = literal(text, &values[..end], names.0, names.1)
        {
            records.push(record);
        }
    });
    records
}

fn return_ends(values: &[Token<'_>], end: usize) -> bool {
    matches!(
        values.get(end).map(|token| token.text),
        None | Some(";" | "end" | "else" | "elseif" | "until")
    )
}

fn visit_returns(text: &str, tokens: &[Token<'_>], mut visit: impl FnMut(&[Token<'_>])) -> bool {
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        if token.text == "function" {
            let Some(end) = nested_function_end(text, tokens, index) else {
                return false;
            };
            index = end;
            continue;
        }
        if token.text == "return" {
            visit(&tokens[index + 1..]);
        }
        index += token.close.unwrap_or(0) + 1;
    }
    true
}

fn nested_function_end(text: &str, tokens: &[Token<'_>], function: usize) -> Option<usize> {
    let header = function
        + 1
        + tokens
            .get(function + 1..)?
            .iter()
            .take_while(|token| {
                Language::valid_luau_rename_name(token.text) || matches!(token.text, "." | ":")
            })
            .count();
    let token = tokens.get(header)?;
    if !matches!(token.text, "(" | "<") {
        return None;
    }
    // The first complete function expression identifies its end, including inside if branches.
    for (offset, candidate) in tokens[header..].iter().enumerate() {
        if candidate.text == "end" {
            let code = format!(
                "return function{}",
                &text[token.span.start..candidate.span.end]
            );
            if zeph_luau::authoring::check_syntax(&code).is_ok() {
                return Some(header + offset + 1);
            }
        }
    }
    None
}
