use std::ops::Range;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(super) struct Position {
    pub(super) line: usize,
    pub(super) character: usize,
}

#[derive(Deserialize)]
pub(super) struct Span {
    pub(super) start: Position,
    end: Position,
}

pub(super) struct Source<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> Source<'a> {
    pub(super) fn new(text: &'a str) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(index, _)| index + 1))
            .collect();
        Self { text, starts }
    }

    #[cfg(feature = "luau")]
    pub(super) fn text(&self) -> &'a str {
        self.text
    }

    pub(super) fn position(&self, byte: usize) -> Option<Position> {
        let line = self.starts.partition_point(|start| *start <= byte) - 1;
        let character = self
            .text
            .get(self.starts[line]..byte)?
            .encode_utf16()
            .count();
        Some(Position { line, character })
    }

    pub(super) fn line(&self, line: usize) -> Option<(usize, &'a str)> {
        let start = *self.starts.get(line)?;
        let end = self
            .starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.text.len());
        Some((
            start,
            self.text.get(start..end)?.trim_end_matches(['\r', '\n']),
        ))
    }

    pub(super) fn byte(&self, position: Position) -> Option<usize> {
        let (start, line) = self.line(position.line)?;
        let mut units = 0;
        for (index, ch) in line.char_indices() {
            if units == position.character {
                return Some(start + index);
            }
            units += ch.len_utf16();
            if units > position.character {
                return None;
            }
        }
        (units == position.character).then_some(start + line.len())
    }

    pub(super) fn range(&self, span: Span) -> Option<Range<usize>> {
        let start = self.byte(span.start)?;
        let end = self.byte(span.end)?;
        (start <= end).then_some(start..end)
    }
}

#[derive(Debug)]
pub(super) struct Completion {
    pub(super) label: String,
    pub(super) detail: Option<String>,
    pub(super) range: Range<usize>,
    pub(super) text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    label: String,
    detail: Option<String>,
    insert_text: Option<String>,
    insert_text_format: Option<u32>,
    text_edit: Option<TextEdit>,
    #[serde(default)]
    additional_text_edits: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextEdit {
    range: Option<Span>,
    replace: Option<Span>,
    new_text: String,
}

pub(super) fn completions(
    source: &Source<'_>,
    cursor: usize,
    mut response: Value,
) -> Vec<Completion> {
    if let Some(items) = response
        .as_object_mut()
        .and_then(|object| object.remove("items"))
    {
        response = items;
    }
    let Value::Array(values) = response else {
        return Vec::new();
    };
    let Some(prefix) = source.text.get(..cursor) else {
        return Vec::new();
    };
    let tail = prefix.trim_end_matches(|ch: char| ch.is_ascii_alphanumeric() || ch == '_');
    let fallback = tail.len()..cursor;
    values
        .into_iter()
        .filter_map(|value| {
            let item: Item = serde_json::from_value(value).ok()?;
            if item.insert_text_format == Some(2) || !item.additional_text_edits.is_empty() {
                return None;
            }
            let (range, text) = match item.text_edit {
                Some(edit) => (source.range(edit.range.or(edit.replace)?)?, edit.new_text),
                None => (
                    fallback.clone(),
                    item.insert_text.unwrap_or_else(|| item.label.clone()),
                ),
            };
            (range.start <= cursor && cursor <= range.end && !text.contains('\0')).then_some(
                Completion {
                    label: item.label,
                    detail: item.detail,
                    range,
                    text,
                },
            )
        })
        .take(80)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TokenKind {
    Keyword,
    Type,
    Name,
    Literal,
    Comment,
}

pub(super) struct Token {
    pub(super) bytes: Range<usize>,
    pub(super) kind: TokenKind,
}

pub(super) const TOKEN_TYPES: &[&str] = &[
    "namespace",
    "type",
    "class",
    "enum",
    "interface",
    "struct",
    "typeParameter",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "event",
    "function",
    "method",
    "macro",
    "keyword",
    "modifier",
    "comment",
    "string",
    "number",
    "regexp",
    "operator",
    "decorator",
];

pub(super) fn tokens(source: &Source<'_>, legend: &[String], response: Value) -> Vec<Token> {
    let mut spans = Vec::new();
    visit_semantic_spans(source, &response, |bytes, kind| {
        let kind = match legend.get(kind).map(String::as_str) {
            Some("keyword" | "modifier") => Some(TokenKind::Keyword),
            Some("type" | "class" | "typeParameter" | "enum" | "struct" | "interface") => {
                Some(TokenKind::Type)
            }
            Some("function" | "method" | "property" | "parameter" | "enumMember") => {
                Some(TokenKind::Name)
            }
            Some("number" | "string" | "regexp") => Some(TokenKind::Literal),
            Some("comment") => Some(TokenKind::Comment),
            _ => None,
        };
        if let Some(kind) = kind {
            spans.push(Token { bytes, kind });
        }
    });
    spans
}

pub(super) fn visit_semantic_spans(
    source: &Source<'_>,
    response: &Value,
    mut visit: impl FnMut(Range<usize>, usize),
) {
    let Some(data) = response.get("data").and_then(Value::as_array) else {
        return;
    };
    let (mut line, mut units, mut offset) = (0usize, 0usize, 0usize);
    for token in data.as_chunks::<5>().0 {
        let Some([line_delta, start_delta, length, kind]) = token_values(token) else {
            break;
        };
        let Some(next_line) = line.checked_add(line_delta) else {
            break;
        };
        if line != next_line {
            line = next_line;
            units = 0;
            offset = 0;
        }
        let Some((start, text)) = source.line(line) else {
            break;
        };
        let Some(column) = units.checked_add(start_delta) else {
            break;
        };
        let Some(end) = column.checked_add(length) else {
            break;
        };
        if !advance_utf16(text, &mut offset, &mut units, column) {
            break;
        }
        let from = offset;
        if !advance_utf16(text, &mut offset, &mut units, end) {
            break;
        }
        if from < offset {
            visit(start + from..start + offset, kind);
        }
        // Deltas are relative to the preceding token's start.
        offset = from;
        units = column;
    }
}

fn token_values(token: &[Value]) -> Option<[usize; 4]> {
    let value = |index: usize| usize::try_from(token[index].as_u64()?).ok();
    Some([value(0)?, value(1)?, value(2)?, value(3)?])
}

fn advance_utf16(text: &str, offset: &mut usize, units: &mut usize, target: usize) -> bool {
    for ch in text[*offset..].chars() {
        if *units >= target {
            break;
        }
        *offset += ch.len_utf8();
        *units += ch.len_utf16();
    }
    *units == target
}
