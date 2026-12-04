use std::ops::Range;

use serde::Deserialize;
use serde_json::Value;

use super::protocol::{Source, Span};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Severity {
    Error,
    Warning,
    Note,
}

impl Severity {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warning => "Warning",
            Self::Note => "Note",
        }
    }

    fn from_lsp(value: Option<u32>) -> Self {
        match value {
            Some(2) => Self::Warning,
            Some(3 | 4) => Self::Note,
            _ => Self::Error,
        }
    }
}

pub(super) struct Diagnostic {
    pub(super) line: usize,
    pub(super) bytes: Range<usize>,
    pub(super) severity: Severity,
    pub(super) message: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Mark {
    pub(super) bytes: Range<usize>,
    pub(super) severity: Severity,
}

pub(super) struct Diagnostics {
    pub(super) revision: u64,
    pub(super) items: Vec<Diagnostic>,
    pub(super) marks: Vec<Mark>,
}

#[derive(Deserialize)]
struct DiagnosticItem {
    range: Span,
    severity: Option<u32>,
    message: String,
}

impl Diagnostics {
    #[cfg(feature = "luau")]
    pub(super) fn read_only(revision: u64, text: &str, mut response: Value) -> Self {
        const PROPERTY_ACCESS_VIOLATION: u64 = 1045;
        if let Some(items) = response.get_mut("items").and_then(Value::as_array_mut) {
            items.retain(|item| {
                item["source"] == "Luau"
                    && item["code"].as_u64() == Some(PROPERTY_ACCESS_VIOLATION)
                    && item["message"]
                        .as_str()
                        .is_some_and(|message| message.ends_with("is read-only"))
            });
        }
        Self::parse(revision, text, response)
    }

    #[cfg(feature = "luau")]
    pub(super) fn extend(&mut self, other: Self) {
        for item in other.items {
            if !self
                .items
                .iter()
                .any(|existing| existing.bytes == item.bytes && existing.message == item.message)
            {
                self.items.push(item);
            }
        }
        self.items
            .sort_by_key(|item| (item.severity, item.bytes.start));
        self.items.truncate(256);
        self.marks = underline_marks(&self.items);
    }

    pub(super) fn parse(revision: u64, text: &str, mut response: Value) -> Self {
        let source = Source::new(text);
        let values = response.get_mut("items").and_then(Value::as_array_mut);
        let mut items: Vec<_> = values
            .into_iter()
            .flatten()
            .filter_map(|value| {
                let item: DiagnosticItem = serde_json::from_value(value.take()).ok()?;
                let line = item.range.start.line;
                let mut bytes = source.range(item.range)?;
                if bytes.is_empty() {
                    let (start, line_source) = source.line(line)?;
                    let offset = bytes.start - start;
                    if let Some(ch) = line_source[offset..].chars().next() {
                        bytes.end += ch.len_utf8();
                    } else if let Some(ch) = line_source[..offset].chars().next_back() {
                        bytes.start -= ch.len_utf8();
                    }
                }
                Some(Diagnostic {
                    line,
                    bytes,
                    severity: Severity::from_lsp(item.severity),
                    message: item.message,
                })
            })
            .take(256)
            .collect();
        items.sort_by_key(|item| (item.severity, item.bytes.start));
        let marks = underline_marks(&items);
        Self {
            revision,
            items,
            marks,
        }
    }
}

fn underline_marks(items: &[Diagnostic]) -> Vec<Mark> {
    let mut events = Vec::with_capacity(items.len() * 2);
    for item in items.iter().filter(|item| !item.bytes.is_empty()) {
        events.push((item.bytes.start, item.severity, 1));
        events.push((item.bytes.end, item.severity, -1));
    }
    events.sort_unstable_by_key(|event| event.0);
    let severities = [Severity::Error, Severity::Warning, Severity::Note];
    let mut counts = [0; 3];
    let mut previous = 0;
    let mut marks: Vec<Mark> = Vec::new();
    for (offset, severity, change) in events {
        if previous != offset
            && let Some(level) = counts.iter().position(|&count| count > 0)
        {
            let severity = severities[level];
            if let Some(last) = marks.last_mut()
                && last.severity == severity
                && last.bytes.end == previous
            {
                last.bytes.end = offset;
            } else {
                marks.push(Mark {
                    bytes: previous..offset,
                    severity,
                });
            }
        }
        counts[severity as usize] += change;
        previous = offset;
    }
    marks
}
