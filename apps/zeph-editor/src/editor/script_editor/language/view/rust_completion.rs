use std::{ops::Range, time::Instant};

use super::{Analysis, Language, TokenKind, rust_lexical};
use crate::editor::script_editor::language::protocol::Completion;
use eframe::egui;
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

const MAX_RESULTS: usize = 24;
const KEYWORDS: &[&str] = &[
    "const", "else", "extern", "false", "fn", "for", "if", "let", "match", "move", "mut", "pub",
    "return", "true", "unsafe", "use", "while",
];
const TYPES: &[&str] = &["bool", "f32", "f64", "i32", "i64", "u32", "u64", "usize"];

impl Language {
    pub(super) fn complete_rust_if_ready(&mut self, source: &str, ctx: &egui::Context) {
        let Some(pending) = &self.pending_completion else {
            return;
        };
        let now = Instant::now();
        if pending.ready_at > now {
            ctx.request_repaint_after(pending.ready_at - now);
            return;
        }
        let caret = pending.cursor;
        self.pending_completion = None;
        let completions = candidates(source, caret);
        if completions.is_empty() {
            self.close_completions();
            return;
        }
        self.selected = 0;
        self.requested_cursor = Some((self.revision, caret));
        self.reply = Some(Analysis {
            revision: self.revision,
            cursor: Some(caret),
            source: source.into(),
            tokens: Vec::new(),
            completions,
        });
    }
}

pub(super) fn trigger(source: &str, caret: usize, semantic: bool) -> bool {
    if !semantic {
        return replacement(source, caret).is_some_and(|range| caret - range.start >= 2);
    }
    let Some(prefix) = source.get(..caret) else {
        return false;
    };
    let left = prefix.trim_end_matches(identifier);
    (left.ends_with("::") || left.ends_with('.') || prefix.len() - left.len() >= 2)
        && !rust_lexical::tokens(source)
            .take_while(|token| token.bytes.start <= caret)
            .any(|token| {
                matches!(token.kind, TokenKind::Comment | TokenKind::Literal)
                    && token.bytes.start < caret
                    && caret <= token.bytes.end
            })
}

fn candidates(source: &str, caret: usize) -> Vec<Completion> {
    let Some(range) =
        replacement(source, caret).filter(|_| source.len() <= MAX_SCRIPT_SOURCE_BYTES)
    else {
        return Vec::new();
    };
    if rust_lexical::tokens(source)
        .take_while(|token| token.bytes.start <= caret)
        .any(|token| {
            matches!(token.kind, TokenKind::Comment | TokenKind::Literal)
                && token.bytes.start < caret
                && caret <= token.bytes.end
        })
    {
        return Vec::new();
    }
    let prefix = &source[range.start..caret];
    let mut items: Vec<Completion> = Vec::new();
    let declarations = rust_lexical::tokens(source).filter_map(|token| {
        if token.kind != TokenKind::Keyword {
            return None;
        }
        let (detail, delimiters) = match &source[token.bytes.clone()] {
            "fn" => ("Function declared in this file", &['(', '<'][..]),
            "const" => ("Constant declared in this file", &[':'][..]),
            _ => return None,
        };
        let following = source[token.bytes.end..].trim_start();
        let name = following
            .split(|ch: char| !identifier(ch))
            .next()
            .filter(|name| name.chars().next().is_some_and(identifier_start))?;
        following[name.len()..]
            .trim_start()
            .starts_with(delimiters)
            .then_some((name, detail))
    });
    let fallback = KEYWORDS
        .iter()
        .map(|&name| (name, "Rust keyword"))
        .chain(TYPES.iter().map(|&name| (name, "Rust type")));
    for (name, detail) in declarations.chain(fallback) {
        if name.starts_with(prefix)
            && name != &source[range.clone()]
            && !items.iter().any(|item| item.text == name)
        {
            items.push(Completion {
                label: name.into(),
                detail: Some(detail.into()),
                text: name.into(),
                range: range.clone(),
            });
            if items.len() == MAX_RESULTS {
                break;
            }
        }
    }
    items
}

fn replacement(source: &str, caret: usize) -> Option<Range<usize>> {
    let before = source.get(..caret)?;
    let after = source.get(caret..)?;
    let start = before.trim_end_matches(identifier).len();
    let end = source.len() - after.trim_start_matches(identifier).len();
    let left = before[..start].trim_end();
    if left.ends_with('.') || left.ends_with("::") || left.ends_with('\'') || left.ends_with("r#") {
        return None;
    }
    if start < end && !source[start..end].starts_with(identifier_start) {
        return None;
    }
    Some(start..end)
}

fn identifier(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric() || (!ch.is_ascii() && !ch.is_whitespace())
}

fn identifier_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::script_editor::ScriptDocument;
    use eframe::egui::{Event, Key, Modifiers};

    #[test]
    fn rust_completion_uses_source_declarations_and_replaces_the_whole_identifier() {
        let source =
            "unsafe extern \"C\" { fn position(actor: i32); }\nconst SELF_ACTOR: i32 = 1;\npoZZ";
        let caret = source.len() - 2;
        let items = candidates(source, caret);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "position");
        assert_eq!(&source[items[0].range.clone()], "poZZ");
        assert!(trigger(source, caret, false));
        let source = format!("{source};\nSE");
        assert_eq!(candidates(&source, source.len())[0].text, "SELF_ACTOR");
    }

    #[test]
    fn rust_completion_skips_comments_literals_and_unknown_members() {
        let declaration = "fn position() {}\n";
        for tail in [
            "// po",
            "/* /* nested */ po",
            "\"po",
            "br##\"a \" po",
            "cr##\"a \" po",
            "actor.po",
            "core::po",
        ] {
            let source = format!("{declaration}{tail}");
            assert!(candidates(&source, source.len()).is_empty(), "{tail}");
        }
        let source = "// fn position() {}\npo";
        assert!(candidates(source, source.len()).is_empty());
        assert_eq!(
            candidates("let tick: u6", "let tick: u6".len())[0].text,
            "u64"
        );
    }

    #[test]
    fn rust_completion_replay_accepts_on_tab_and_undoes_one_edit() {
        let context = egui::Context::default();
        let mut language = Language::default();
        let source = "unsafe extern \"C\" { fn position(actor: i32); }\npo";
        let mut open = ScriptDocument {
            id: zeph_asset::AssetId::parse("plugin/motion").unwrap(),
            module: None,
            path: "lib.rs".into(),
            text: source.into(),
            saved: source.into(),
            save_error: None,
            revision: 1,
            #[cfg(feature = "luau")]
            syntax_error: None,
            #[cfg(feature = "luau")]
            syntax_edited_at: None,
        };
        let key = |key, modifiers| Event::Key {
            key,
            modifiers,
            physical_key: None,
            repeat: false,
            pressed: true,
        };
        language.navigation.jump(open.revision, source.len());
        let mut frame = |open: &mut ScriptDocument, events| {
            let revision = open.revision;
            let _ = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(440.0, 330.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    language.edit(ui, open, revision);
                },
            );
        };
        frame(&mut open, vec![]);
        frame(&mut open, vec![key(Key::Space, Modifiers::CTRL)]);
        frame(&mut open, vec![key(Key::Escape, Modifiers::NONE)]);
        let id = super::super::source_id(&open, open.revision);
        assert!(context.memory(|memory| memory.has_focus(id)));
        assert_eq!(open.text, source);
        frame(&mut open, vec![key(Key::Space, Modifiers::CTRL)]);
        frame(&mut open, vec![key(Key::Tab, Modifiers::NONE)]);
        assert!(open.text.ends_with("\nposition"), "{}", open.text);
        frame(&mut open, vec![key(Key::Z, Modifiers::COMMAND)]);
        assert_eq!(open.text, source);
    }
}
