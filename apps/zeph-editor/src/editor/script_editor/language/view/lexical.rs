use std::ops::Range;

use super::{Token, TokenKind};

pub(super) fn tokens(source: &str) -> impl Iterator<Item = Token> + '_ {
    styled_tokens(source, false)
}

#[cfg(feature = "luau")]
pub(in crate::editor::script_editor::language) fn declaration_keywords(
    source: &str,
) -> impl Iterator<Item = &str> {
    styled_tokens(source, true)
        .filter(|token| token.kind == TokenKind::Keyword)
        .map(|token| &source[token.bytes])
}

fn styled_tokens(source: &str, include_const: bool) -> impl Iterator<Item = Token> + '_ {
    lex::<false>(source, include_const)
        .filter_map(|(bytes, kind)| kind.map(|kind| Token { bytes, kind }))
}

#[cfg(feature = "luau")]
pub(in crate::editor::script_editor::language) fn syntax_spans(
    source: &str,
) -> impl Iterator<Item = Range<usize>> + '_ {
    lex::<true>(source, false)
        .filter_map(|(bytes, kind)| (kind != Some(TokenKind::Comment)).then_some(bytes))
}

fn lex<const INCLUDE_SYNTAX: bool>(
    source: &str,
    include_const: bool,
) -> impl Iterator<Item = (Range<usize>, Option<TokenKind>)> + '_ {
    let bytes = source.as_bytes();
    let mut at = 0;
    let mut interpolations = Vec::new();
    std::iter::from_fn(move || {
        while let Some(&first) = bytes.get(at) {
            let start = at;
            at += 1;
            let kind = match first {
                b'-' if bytes.get(at) == Some(&b'-') => {
                    at += 1;
                    at += long_end(&bytes[at..]).unwrap_or_else(|| {
                        bytes[at..]
                            .iter()
                            .position(|&byte| matches!(byte, b'\n' | b'\r'))
                            .unwrap_or(bytes.len() - at)
                    });
                    Some(TokenKind::Comment)
                }
                b'[' => long_end(&bytes[start..]).map(|end| {
                    at = start + end;
                    TokenKind::Literal
                }),
                b'\'' | b'"' | b'`' => {
                    at += string_section(&bytes[at..], first, &mut interpolations);
                    Some(TokenKind::Literal)
                }
                b'{' => {
                    if let Some(depth) = interpolations.last_mut() {
                        *depth += 1;
                    }
                    None
                }
                b'}' if interpolations.last() == Some(&0) => {
                    interpolations.pop();
                    at += string_section(&bytes[at..], b'`', &mut interpolations);
                    Some(TokenKind::Literal)
                }
                b'}' => {
                    if let Some(depth) = interpolations.last_mut() {
                        *depth -= 1;
                    }
                    None
                }
                b'.' if bytes.get(at) == Some(&b'.') => {
                    at += 1 + usize::from(bytes.get(at + 1) == Some(&b'.'));
                    None
                }
                b'-' if bytes.get(at) == Some(&b'>') => {
                    at += 1;
                    None
                }
                b'0'..=b'9' | b'.'
                    if first != b'.' || bytes.get(at).is_some_and(u8::is_ascii_digit) =>
                {
                    at += number_tail(&bytes[at..]);
                    Some(TokenKind::Literal)
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                    while bytes
                        .get(at)
                        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                    {
                        at += 1;
                    }
                    let word = &source[start..at];
                    if include_const && word == "const" {
                        Some(TokenKind::Keyword)
                    } else {
                        word_kind(word, &source[at..])
                    }
                }
                _ if first.is_ascii_graphic() => None,
                _ => continue,
            };
            if INCLUDE_SYNTAX || kind.is_some() {
                return Some((start..at, kind));
            }
        }
        None
    })
}

fn word_kind(word: &str, rest: &str) -> Option<TokenKind> {
    Some(match word {
        "nil" | "false" | "true" => TokenKind::Literal,
        "continue" | "export" => TokenKind::Keyword,
        _ if reserved_word(word) => TokenKind::Keyword,
        "type" if !rest.trim_start().starts_with('(') => TokenKind::Keyword,
        "any"
        | "boolean"
        | "buffer"
        | "never"
        | "number"
        | "string"
        | "thread"
        | "unknown"
        | "vector"
        | "ZephActor"
        | "ZephEntityUpdate"
        | "ZephConfiguredUpdate"
        | "ZephMove"
        | "ZephTriggerEvent"
        | "ZephVisualPointerEvent"
        | "ZephGameplayContext"
        | "ZephWidgetState"
        | "ZephWidgetPatch"
        | "ZephUiActivation"
        | "ZephGameplayWrites"
        | "ZephGameplayUpdate" => TokenKind::Type,
        _ => return None,
    })
}

pub(super) fn reserved_word(word: &str) -> bool {
    matches!(
        word,
        "and"
            | "break"
            | "do"
            | "else"
            | "elseif"
            | "end"
            | "false"
            | "for"
            | "function"
            | "if"
            | "in"
            | "local"
            | "nil"
            | "not"
            | "or"
            | "repeat"
            | "return"
            | "then"
            | "true"
            | "until"
            | "while"
    )
}

fn long_end(bytes: &[u8]) -> Option<usize> {
    let open = bracket_length(bytes, b'[')?;
    let after_open = &bytes[open..];
    Some(
        after_open
            .iter()
            .enumerate()
            .find_map(|(index, &byte)| {
                (byte == b']' && bracket_length(&after_open[index..], b']') == Some(open))
                    .then_some(open + index + open)
            })
            .unwrap_or(bytes.len()),
    )
}

fn bracket_length(bytes: &[u8], bracket: u8) -> Option<usize> {
    if bytes.first() != Some(&bracket) {
        return None;
    }
    let last = 1 + bytes[1..].iter().take_while(|&&byte| byte == b'=').count();
    (bytes.get(last) == Some(&bracket)).then_some(last + 1)
}

fn string_section(bytes: &[u8], delimiter: u8, interpolations: &mut Vec<usize>) -> usize {
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            _ if byte == delimiter => return at + 1,
            b'\n' | b'\r' => return at,
            b'{' if delimiter == b'`' => {
                interpolations.push(0);
                return at + 1;
            }
            b'\\' => {
                at += match bytes.get(at + 1) {
                    Some(b'z') => {
                        2 + bytes[at + 2..]
                            .iter()
                            .take_while(|byte| byte.is_ascii_whitespace())
                            .count()
                    }
                    Some(b'\r') if bytes.get(at + 2) == Some(&b'\n') => 3,
                    Some(b'u') if bytes.get(at + 2) == Some(&b'{') => 3,
                    Some(_) => 2,
                    None => 1,
                };
            }
            _ => at += 1,
        }
    }
    at
}

fn number_tail(bytes: &[u8]) -> usize {
    let mut at = bytes
        .iter()
        .take_while(|&&byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'_'))
        .count();
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
    }
    at + bytes[at..]
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
        .count()
}
