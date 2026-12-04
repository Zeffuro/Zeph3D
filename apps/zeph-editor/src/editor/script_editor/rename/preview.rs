use super::super::language::{RenamePosition, RenameTextEdit};
use std::ops::Range;
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

const MAX_FILE_EDITS: usize = 1024;

pub(super) struct Preview {
    pub(super) text: String,
    pub(super) hunks: Vec<Hunk>,
    pub(super) edits: usize,
}

pub(super) struct Hunk {
    pub(super) before_line: usize,
    pub(super) after_line: usize,
    pub(super) before: String,
    pub(super) after: String,
}

struct Edit<'a> {
    bytes: Range<usize>,
    start_line: usize,
    end_line: usize,
    replacement: &'a str,
}

pub(super) fn build(text: &str, edits: &[RenameTextEdit]) -> Result<Option<Preview>, String> {
    if edits.is_empty() {
        return Ok(None);
    }
    if text.len() > MAX_SCRIPT_SOURCE_BYTES || edits.len() > MAX_FILE_EDITS {
        return Err("The file or edit count exceeds the rename preview limit.".into());
    }
    let lines = lines(text);
    let mut planned = edits
        .iter()
        .map(|edit| {
            let start = byte_offset(text, &lines, &edit.range.start)?;
            let end = byte_offset(text, &lines, &edit.range.end)?;
            if start > end {
                return Err("The language server returned a reversed rename range.".into());
            }
            Ok(Edit {
                bytes: start..end,
                start_line: edit.range.start.line as usize,
                end_line: edit.range.end.line as usize,
                replacement: &edit.new_text,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    planned.sort_unstable_by_key(|edit| edit.bytes.start);
    if planned.windows(2).any(|pair| {
        pair[0].bytes.end > pair[1].bytes.start || pair[0].bytes.start == pair[1].bytes.start
    }) {
        return Err("The language server returned overlapping or ambiguous rename edits.".into());
    }

    planned.retain(|edit| text[edit.bytes.clone()] != *edit.replacement);
    if planned.is_empty() {
        return Ok(None);
    }
    let removed = planned.iter().map(|edit| edit.bytes.len()).sum::<usize>();
    let output_len = planned.iter().try_fold(text.len() - removed, |len, edit| {
        len.checked_add(edit.replacement.len())
            .filter(|&len| len <= MAX_SCRIPT_SOURCE_BYTES)
            .ok_or("Renaming would exceed the script source size limit.")
    })?;
    Ok(make_preview(text, &lines, &planned, output_len))
}

fn make_preview(
    text: &str,
    original_lines: &[Range<usize>],
    edits: &[Edit<'_>],
    output_len: usize,
) -> Option<Preview> {
    let mut output = String::with_capacity(output_len);
    let mut spans = Vec::new();
    let mut cursor = 0;
    let mut first = 0;
    while first < edits.len() {
        let start_line = edits[first].start_line;
        let mut end_line = edits[first].end_line;
        let mut next = first + 1;
        while next < edits.len() && edits[next].start_line <= end_line {
            end_line = end_line.max(edits[next].end_line);
            next += 1;
        }

        let start = original_lines[start_line].start;
        let end = original_lines[end_line].end;
        output.push_str(&text[cursor..start]);
        let after_start = output.len();
        cursor = start;
        for edit in &edits[first..next] {
            output.push_str(&text[cursor..edit.bytes.start]);
            output.push_str(edit.replacement);
            cursor = edit.bytes.end;
        }
        output.push_str(&text[cursor..end]);
        spans.push((start_line, start..end, after_start..output.len()));
        cursor = end;
        first = next;
    }
    output.push_str(&text[cursor..]);
    if output == text {
        return None;
    }

    let output_lines = lines(&output);
    let hunks = spans
        .into_iter()
        .filter_map(|(start_line, before, after)| {
            let after_line = output_lines.partition_point(|line| line.start <= after.start);
            let before = &text[before];
            let after = &output[after];
            (before != after).then(|| Hunk {
                before_line: start_line + 1,
                after_line,
                before: before.to_owned(),
                after: after.to_owned(),
            })
        })
        .collect();
    Some(Preview {
        text: output,
        hunks,
        edits: edits.len(),
    })
}

fn lines(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for (end, newline) in text.match_indices(['\r', '\n']) {
        if end < start {
            continue;
        }
        ranges.push(start..end);
        start = end
            + if newline == "\r" && text.as_bytes().get(end + 1) == Some(&b'\n') {
                2
            } else {
                1
            };
    }
    ranges.push(start..text.len());
    ranges
}

fn byte_offset(
    text: &str,
    lines: &[Range<usize>],
    position: &RenamePosition,
) -> Result<usize, String> {
    let invalid = || {
        format!(
            "The language server returned an invalid rename position (line {}, UTF-16 column {}).",
            u64::from(position.line) + 1,
            u64::from(position.character) + 1
        )
    };
    let line = lines.get(position.line as usize).ok_or_else(invalid)?;
    let column = position.character as usize;
    let source = &text[line.clone()];
    if source.is_ascii() {
        return (column <= source.len())
            .then(|| line.start + column)
            .ok_or_else(invalid);
    }
    let mut units = 0;
    for (byte, ch) in source.char_indices() {
        if units == column {
            return Ok(line.start + byte);
        }
        units += ch.len_utf16();
        if units > column {
            return Err(invalid());
        }
    }
    (units == column).then_some(line.end).ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::script_editor::language::RenameRange;

    fn edit(start: (u32, u32), end: (u32, u32), text: &str) -> RenameTextEdit {
        RenameTextEdit {
            range: RenameRange {
                start: RenamePosition {
                    line: start.0,
                    character: start.1,
                },
                end: RenamePosition {
                    line: end.0,
                    character: end.1,
                },
            },
            new_text: text.into(),
        }
    }

    #[test]
    fn rename_preview_preserves_crlf_and_unselected_occurrences() {
        let original = "é😀 = old + old -- old\r\nlocal old = 1\r\nold\r\n";
        let edits = [
            edit((2, 0), (2, 3), "new_name"),
            edit((0, 12), (0, 15), "new_name"),
            edit((0, 6), (0, 9), "new_name"),
        ];
        let preview = build(original, &edits).unwrap().unwrap();
        assert_eq!(
            preview.text,
            "é😀 = new_name + new_name -- old\r\nlocal old = 1\r\nnew_name\r\n"
        );
        assert_eq!(preview.edits, 3);
        assert_eq!(preview.hunks.len(), 2);
        assert_eq!(preview.hunks[0].before_line, 1);
        assert_eq!(preview.hunks[0].before, "é😀 = old + old -- old");
        assert_eq!(preview.hunks[0].after, "é😀 = new_name + new_name -- old");
        assert_eq!(preview.hunks[1].before_line, 3);
        assert_eq!(preview.hunks[1].after_line, 3);
    }

    #[test]
    fn rename_preview_accounts_for_lines_added_and_removed() {
        let edits = [
            edit((0, 0), (1, 0), "new\r\nextra\r\n"),
            edit((3, 0), (4, 0), ""),
            edit((5, 0), (5, 3), "new"),
        ];
        let preview = build("old\r\nkeep\r\r\nold\nkeep\nold", &edits)
            .unwrap()
            .unwrap();
        assert_eq!(preview.text, "new\r\nextra\r\nkeep\r\r\nkeep\nnew");
        let hunks = &preview.hunks;
        assert_eq!((hunks[0].before_line, hunks[0].after_line), (1, 1));
        assert_eq!(hunks[0].before, "old\r\nkeep");
        assert_eq!(hunks[0].after, "new\r\nextra\r\nkeep");
        assert_eq!((hunks[1].before_line, hunks[1].after_line), (4, 5));
        assert_eq!((hunks[2].before_line, hunks[2].after_line), (6, 6));
    }

    #[test]
    fn rename_preview_rejects_bad_positions_and_ranges() {
        for invalid in [
            edit((0, 1), (0, 3), "new"),
            edit((0, 2), (0, 4), "new"),
            edit((0, 3), (0, 2), "new"),
            edit((2, 0), (2, 0), "new"),
            edit((0, 3), (0, u32::MAX), "new"),
            edit((1, 0), (0, 3), "new"),
        ] {
            assert!(build("😀a\r\n", &[invalid]).is_err());
        }
        let at_eof = edit((1, 0), (1, 0), "new");
        assert_eq!(
            build("😀a\r\n", &[at_eof]).unwrap().unwrap().text,
            "😀a\r\nnew"
        );
    }

    #[test]
    fn rename_preview_rejects_overlaps_duplicates_and_ambiguous_insertions() {
        for pair in [
            [edit((0, 0), (0, 2), "a"), edit((0, 1), (0, 3), "b")],
            [edit((0, 0), (0, 3), "a"), edit((0, 0), (0, 3), "a")],
            [edit((0, 1), (0, 1), "a"), edit((0, 1), (0, 1), "b")],
            [edit((0, 1), (0, 3), "yz"), edit((0, 1), (0, 1), "b")],
        ] {
            assert!(build("xyz", &pair).is_err());
        }
        let adjacent = [edit((0, 0), (0, 1), "a"), edit((0, 1), (0, 2), "b")];
        assert_eq!(build("xyz", &adjacent).unwrap().unwrap().text, "abz");
    }

    #[test]
    fn rename_preview_reports_no_changes_and_enforces_source_limit() {
        assert!(build("old", &[]).unwrap().is_none());
        assert!(
            build("old", &[edit((0, 0), (0, 3), "old")])
                .unwrap()
                .is_none()
        );
        let compensating = [edit((0, 0), (0, 1), ""), edit((0, 1), (0, 1), "o")];
        assert!(build("old", &compensating).unwrap().is_none());
        let source = "x".repeat(MAX_SCRIPT_SOURCE_BYTES);
        assert!(build(&source, &[edit((0, 0), (0, 1), "xx")]).is_err());
        let oversized = format!("{source}x");
        assert!(build(&oversized, &[edit((0, 0), (0, 1), "")]).is_err());
        let edits = (0..=MAX_FILE_EDITS)
            .map(|_| edit((0, 0), (0, 1), "a"))
            .collect::<Vec<_>>();
        assert!(build("x", &edits).is_err());
    }
}
