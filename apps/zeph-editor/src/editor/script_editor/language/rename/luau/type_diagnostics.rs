use std::{collections::HashMap, ops::Range};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use super::{Server, Source};
use crate::editor::script_editor::language::protocol::Span;

#[derive(Deserialize)]
struct Report {
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    range: Span,
    severity: Option<u32>,
    code: Option<Value>,
    source: Option<String>,
    message: String,
}

pub(super) struct TypeDiagnostic {
    start: usize,
    code: u64,
    message: String,
}

pub(super) fn read(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
) -> Result<Vec<TypeDiagnostic>> {
    let response = server.request(
        "textDocument/diagnostic",
        json!({"textDocument": {"uri": uri.as_str()}}),
    )?;
    let report: Report =
        serde_json::from_value(response).context("Invalid Luau diagnostic report")?;
    Ok(report
        .items
        .into_iter()
        .filter_map(|item| {
            let code = item.code?.as_u64()?;
            if item.source.as_deref() != Some("Luau")
                || (!matches!(item.severity, None | Some(1)) && code != 19)
            {
                return None;
            }
            Some(TypeDiagnostic {
                start: source.byte(item.range.start)?,
                code,
                message: item.message,
            })
        })
        .collect())
}

pub(super) fn verify(
    original: &[TypeDiagnostic],
    proposed: Vec<TypeDiagnostic>,
    old_ranges: &[Range<usize>],
    new_ranges: &[Range<usize>],
    old_name: &str,
    new_name: &str,
) -> Result<()> {
    let mut existing = HashMap::new();
    for item in original {
        let start = remap(item.start, old_ranges, new_ranges);
        let message = normalize_name(&item.message, old_name);
        *existing.entry((start, item.code, message)).or_insert(0_u32) += 1;
    }
    for item in proposed {
        let message = normalize_name(&item.message, new_name);
        match existing.get_mut(&(item.start, item.code, message)) {
            Some(count) if *count > 0 => *count -= 1,
            _ => bail!(
                "The proposed rename introduces a Luau diagnostic. {}",
                item.message
            ),
        }
    }
    Ok(())
}

fn normalize_name(message: &str, name: &str) -> String {
    let mut result = String::new();
    let mut cursor = 0;
    let is_identifier = |ch: u8| ch.is_ascii_alphanumeric() || ch == b'_';
    for (start, _) in message.match_indices(name) {
        let end = start + name.len();
        if (start > 0 && is_identifier(message.as_bytes()[start - 1]))
            || message
                .as_bytes()
                .get(end)
                .copied()
                .is_some_and(is_identifier)
        {
            continue;
        }
        result.push_str(&message[cursor..start]);
        result.push_str("<field>");
        cursor = end;
    }
    result.push_str(&message[cursor..]);
    result
}

pub(super) fn remap(offset: usize, original: &[Range<usize>], proposed: &[Range<usize>]) -> usize {
    let index = original.partition_point(|range| range.start <= offset);
    if index == 0 {
        return offset;
    }
    let old = &original[index - 1];
    let new = &proposed[index - 1];
    if offset < old.end {
        new.start
    } else {
        new.end + (offset - old.end)
    }
}
