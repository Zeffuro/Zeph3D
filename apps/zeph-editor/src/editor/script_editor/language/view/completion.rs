use std::ops::Range;

use eframe::egui;

use super::super::protocol::Completion;
use super::{TokenKind, lexical};

fn identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn prefix_range(source: &str, caret: usize) -> Option<Range<usize>> {
    let bytes = source.as_bytes().get(..caret)?;
    let len = bytes
        .iter()
        .rev()
        .take_while(|&&byte| identifier_byte(byte))
        .count();
    let start = caret - len;
    let first = *bytes.get(start)?;
    identifier_start(first).then_some(start..caret)
}

pub(super) fn in_code(source: &str, caret: usize) -> bool {
    let Some(prefix) = source.get(..caret) else {
        return false;
    };
    lexical::tokens(prefix).last().is_none_or(|token| {
        token.bytes.end != caret || !matches!(token.kind, TokenKind::Comment | TokenKind::Literal)
    })
}

pub(super) fn trigger(source: &str, caret: usize) -> Option<bool> {
    let prefix = source.get(..caret)?;
    let immediate =
        prefix.ends_with(['.', ':']) && !prefix.ends_with("..") && !prefix.ends_with("::");
    let identifier = prefix_range(source, caret)
        .is_some_and(|range| range.len() >= 2 || source[..range.start].ends_with(['.', ':']));
    ((immediate || identifier) && in_code(source, caret)).then_some(immediate)
}

pub(super) fn inline_index(items: &[Completion], source: &str, caret: usize) -> Option<usize> {
    let range = prefix_range(source, caret)?;
    let tail = source.get(caret..)?.split(['\r', '\n']).next()?;
    if !tail.trim().is_empty() {
        return None;
    }
    let prefix = &source[range.clone()];
    let mut matching = items.iter().enumerate().filter(|(_, item)| {
        item.range == range
            && item.text.starts_with(prefix)
            && item.text.bytes().all(identifier_byte)
    });
    let (index, item) = matching.next()?;
    (item.text.len() > prefix.len() && matching.next().is_none()).then_some(index)
}

pub(super) fn paint_inline(ui: &egui::Ui, item: &Completion, cursor: egui::Rect, clip: egui::Rect) {
    let suffix = &item.text[item.range.len()..];
    ui.painter().with_clip_rect(clip).text(
        cursor.left_center(),
        egui::Align2::LEFT_CENTER,
        suffix,
        egui::TextStyle::Monospace.resolve(ui.style()),
        ui.visuals().weak_text_color().gamma_multiply(0.7),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luau_automatic_completion_distinguishes_identifiers_members_and_literals() {
        let trigger = |source: &str| super::trigger(source, source.len());
        assert_eq!(trigger("return ac"), Some(false));
        assert_eq!(trigger("return a"), None);
        assert_eq!(trigger("return actor."), Some(true));
        assert_eq!(trigger("return actor:i"), Some(false));
        assert_eq!(trigger("return actor.."), None);
        assert_eq!(trigger("return a::"), None);
        assert_eq!(trigger("return 12e"), None);
        for source in [
            "-- actor.",
            "'actor.i",
            "`actor.i",
            "--[==[ actor.i",
            "[=[actor.",
        ] {
            assert_eq!(trigger(source), None, "{source}");
        }
        assert_eq!(trigger("`hello {actor.i"), Some(false));
        assert_eq!(trigger("-- comment\r\nreturn ac"), Some(false));
        assert_eq!(trigger("[=[closed]=] .. ac"), Some(false));
    }

    #[test]
    fn luau_inline_completion_requires_one_exact_identifier_extension_without_overlap() {
        let item = |text: &str, range| Completion {
            label: text.into(),
            detail: None,
            text: text.into(),
            range,
        };
        let source = "local π = 1\r\nreturn ac";
        let caret = source.len();
        let range = caret - 2..caret;
        let items = [item("cached", range.clone()), item("actor", range.clone())];
        assert_eq!(inline_index(&items, source, caret), Some(1));
        assert_eq!(inline_index(&items, &format!("{source}()"), caret), None);
        assert_eq!(
            inline_index(
                &[item("actor", range.clone()), item("active", range.clone())],
                source,
                caret
            ),
            None
        );
        for value in ["Actor", "ac", "actor()", "actor\nmore"] {
            assert_eq!(
                inline_index(&[item(value, range.clone())], source, caret),
                None
            );
        }
    }
}
