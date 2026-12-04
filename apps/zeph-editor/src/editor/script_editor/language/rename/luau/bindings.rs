use std::ops::Range;

use super::{Language, RenameKind, RenameTextEdit, Source, bytes};
use crate::editor::script_editor::language::view::lexical::syntax_spans;

struct Lexeme<'a> {
    text: &'a str,
    span: Range<usize>,
}

#[derive(Default)]
pub(super) struct Bindings {
    pub(super) kind: Option<RenameKind>,
    pub(super) member_names: Vec<Range<usize>>,
}

pub(super) fn scan(text: &str, source: &Source<'_>, edits: &[RenameTextEdit]) -> Bindings {
    let edits = edits
        .iter()
        .filter_map(|edit| bytes(source, edit.range))
        .collect::<Vec<_>>();
    if edits.is_empty() {
        return Bindings::default();
    }
    let tokens = syntax_spans(text)
        .map(|span| Lexeme {
            text: &text[span.clone()],
            span,
        })
        .collect::<Vec<_>>();
    let selected = |span: &Range<usize>| {
        edits
            .binary_search_by_key(&span.start, |range| range.start)
            .is_ok_and(|index| edits[index] == *span)
    };
    let local = tokens.iter().enumerate().any(|(index, token)| {
        let rest = &tokens[index + 1..];
        match token.text {
            "for" => loop_binding(rest, |token| selected(&token.span)),
            "function" => explicit_receiver(rest).is_some_and(|token| selected(&token.span)),
            _ => false,
        }
    });
    if local {
        return Bindings {
            kind: Some(RenameKind::Variable),
            ..Bindings::default()
        };
    }
    // The provider omits semantic tags on quoted keys.
    let quoted = tokens.windows(3).any(|window| {
        matches!(window, [open, key, close]
            if open.text == "["
                && close.text == "]"
                && matches!(key.text.as_bytes().first(), Some(b'\'' | b'"' | b'['))
                && edits.get(edits.partition_point(|span| span.end <= key.span.start))
                    .is_some_and(|span| span.start < key.span.end))
    });
    if quoted {
        return Bindings {
            kind: Some(RenameKind::Member),
            ..Bindings::default()
        };
    }
    let member_names = tokens
        .windows(3)
        .filter_map(|window| match window {
            [before, name, after]
                if (before.text == "."
                    || (matches!(before.text, "{" | "," | ";") && after.text == "="))
                    && Language::valid_luau_rename_name(name.text)
                    && selected(&name.span) =>
            {
                Some(name.span.clone())
            }
            _ => None,
        })
        .collect();
    Bindings {
        kind: None,
        member_names,
    }
}

pub(super) fn colon_method(text: &str, start: usize) -> bool {
    let (previous, last) =
        syntax_spans(&text[..start]).fold((None, None), |(_, last), span| (last, Some(span)));
    // For bracketed attributes the implicit receiver can point inside the list.
    let start = match (previous, last) {
        (Some(at), Some(open))
            if &text[at.start..at.end] == "@" && &text[open.start..open.end] == "[" =>
        {
            at.start
        }
        _ => start,
    };
    let mut tokens = syntax_spans(&text[start..])
        .map(|span| &text[start + span.start..start + span.end])
        .peekable();
    while tokens.next_if_eq(&"@").is_some() {
        if tokens.next_if_eq(&"[").is_some() {
            let mut depth = 1;
            for token in tokens.by_ref() {
                match token {
                    "[" => depth += 1,
                    "]" => depth -= 1,
                    _ => (),
                }
                if depth == 0 {
                    break;
                }
            }
            if depth != 0 {
                return false;
            }
        } else if !tokens.next().is_some_and(Language::valid_luau_rename_name) {
            return false;
        }
    }
    if tokens.next() != Some("function") {
        return false;
    }
    loop {
        if !tokens.next().is_some_and(Language::valid_luau_rename_name) {
            return false;
        }
        match tokens.next() {
            Some(".") => (),
            Some(":") => {
                return tokens.next().is_some_and(Language::valid_luau_rename_name)
                    && matches!(tokens.next(), Some("<" | "("));
            }
            _ => return false,
        }
    }
}

pub(super) fn member_uses<'a>(
    text: &'a str,
    name: &'a str,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    let mut previous: Option<Range<usize>> = None;
    let mut before_previous = "";
    syntax_spans(text).filter_map(move |span| {
        let token = &text[span.clone()];
        let last = previous.replace(span.clone());
        let previous_token = last.as_ref().map_or("", |last| &text[last.clone()]);
        let access = if token == name && matches!(previous_token, "." | ":") {
            Some((span.start, span.start))
        } else if token == "]" && before_previous == "[" && quoted_name(previous_token, name) {
            // The provider defines literal keys from the closing bracket.
            last.map(|key| (key.start + 1, span.start))
        } else {
            None
        };
        before_previous = previous_token;
        access
    })
}

fn quoted_name(token: &str, name: &str) -> bool {
    let Some(quote @ ('\'' | '"')) = token.chars().next() else {
        return false;
    };
    token
        .strip_prefix(quote)
        .and_then(|value| value.strip_suffix(quote))
        == Some(name)
}

fn loop_binding(mut tokens: &[Lexeme<'_>], selected: impl Fn(&Lexeme<'_>) -> bool) -> bool {
    let mut matched = false;
    let mut first = true;
    while let Some((binding, rest)) = tokens.split_first() {
        if !Language::valid_luau_rename_name(binding.text) {
            return false;
        }
        matched |= selected(binding);
        tokens = rest;
        if tokens.first().is_some_and(|token| token.text == ":") {
            let Some(after_type) = after_annotation(&tokens[1..]) else {
                return false;
            };
            tokens = after_type;
        }
        match tokens.first().map(|token| token.text) {
            Some("in") => return matched,
            Some("=") => return first && matched,
            Some(",") => {
                first = false;
                tokens = &tokens[1..];
            }
            _ => return false,
        }
    }
    false
}

fn explicit_receiver<'a, 'text>(mut tokens: &'a [Lexeme<'text>]) -> Option<&'a Lexeme<'text>> {
    if tokens
        .first()
        .is_some_and(|token| Language::valid_luau_rename_name(token.text))
    {
        tokens = &tokens[1..];
        while let [separator, name, rest @ ..] = tokens {
            if !matches!(separator.text, "." | ":") || !Language::valid_luau_rename_name(name.text)
            {
                break;
            }
            tokens = rest;
        }
    }
    if tokens.first().is_some_and(|token| token.text == "<") {
        tokens = after_group(tokens, false)?;
    }
    let [open, parameter, next, ..] = tokens else {
        return None;
    };
    (open.text == "(" && parameter.text == "self" && matches!(next.text, ":" | "," | ")"))
        .then_some(parameter)
}

fn after_annotation<'a, 'text>(mut tokens: &'a [Lexeme<'text>]) -> Option<&'a [Lexeme<'text>]> {
    let mut previous = "";
    while let Some((token, rest)) = tokens.split_first() {
        match token.text {
            "," | "=" | "in" => return Some(tokens),
            "(" | "{" | "[" | "<" => {
                tokens = after_group(tokens, token.text == "(" && previous == "typeof")?;
                previous = "";
            }
            _ => {
                previous = token.text;
                tokens = rest;
            }
        }
    }
    None
}

fn after_group<'a, 'text>(
    tokens: &'a [Lexeme<'text>],
    expression: bool,
) -> Option<&'a [Lexeme<'text>]> {
    let mut groups = vec![(closer(tokens.first()?.text, expression)?, expression)];
    let mut previous = "";
    for (index, token) in tokens.iter().enumerate().skip(1) {
        let &(close, expression) = groups.last()?;
        if close == token.text {
            groups.pop();
            if groups.is_empty() {
                return Some(&tokens[index + 1..]);
            }
        } else if let Some(close) = closer(token.text, expression) {
            // Inside typeof(...) comparisons use the same tokens as type arguments.
            groups.push((
                close,
                expression || (token.text == "(" && previous == "typeof"),
            ));
        }
        previous = token.text;
    }
    None
}

fn closer(open: &str, expression: bool) -> Option<&'static str> {
    match open {
        "(" => Some(")"),
        "{" => Some("}"),
        "[" => Some("]"),
        "<" if !expression => Some(">"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::script_editor::language::rename::{RenamePosition, RenameRange};

    #[test]
    fn luau_binding_scan_selects_exact_declaration_spans() {
        for (text, name, expected) in [
            ("for stride: number = 1, 5 do end", "stride", true),
            (
                "local label = \"🚀\"; for a: typeof(if x < y then x else y),\n --[[for __fake = 1, 2 do end]] stride: Pair<() -> A, B<C>> in iterator do end",
                "stride",
                true,
            ),
            (
                "return function<T, U>(--[[self]] self: T, other: U) end",
                "self",
                true,
            ),
            (
                "for a: Pair<Stride, number>, b in iterator do end",
                "Stride",
                false,
            ),
            ("for a = stride, 5 do end", "stride", false),
            ("return function(a, self: number) end", "self", false),
            ("local label = `for stride = 1, 5 do end`", "stride", false),
            ("--[=[for stride = 1, 5 do end]=]", "stride", false),
        ] {
            let source = Source::new(text);
            let start = text.rfind(name).unwrap();
            let position = |byte| {
                let position = source.position(byte).unwrap();
                RenamePosition {
                    line: position.line.try_into().unwrap(),
                    character: position.character.try_into().unwrap(),
                }
            };
            let edits = [RenameTextEdit {
                range: RenameRange {
                    start: position(start),
                    end: position(start + name.len()),
                },
                new_text: "replacement".into(),
            }];
            assert_eq!(
                matches!(scan(text, &source, &edits).kind, Some(RenameKind::Variable)),
                expected,
                "{text}"
            );
        }
    }
}
