use std::ops::Range;

use super::{Token, TokenKind};

pub(super) fn rust_header_start(source: &str) -> usize {
    let body = source.strip_prefix('\u{feff}').unwrap_or(source);
    let bom = source.len() - body.len();
    if body
        .strip_prefix("#!")
        .is_some_and(|tail| !tail.trim_start().starts_with('['))
    {
        return bom + body.find('\n').map_or(body.len(), |newline| newline + 1);
    }
    bom
}

pub(super) fn tokens(source: &str, comment: Range<usize>) -> Vec<Token> {
    let comment_start = comment.start;
    let comment = &source[comment];
    let marker = ["--@property", "//@property"].into_iter().find(|marker| {
        comment
            .strip_prefix(*marker)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
    });
    let Some(marker) = marker else {
        return Vec::new();
    };
    let mut tokens = vec![Token {
        bytes: comment_start..comment_start + marker.len(),
        kind: TokenKind::Keyword,
    }];
    let bytes = comment.as_bytes();
    let mut end = marker.len();
    while let Some(&first) = bytes.get(end) {
        let start = end;
        end += 1;
        let kind = match first {
            b'"' => {
                while let Some(&byte) = bytes.get(end) {
                    end += 1;
                    match byte {
                        b'"' => break,
                        b'\\' if end < bytes.len() => end += 1,
                        _ => {}
                    }
                }
                if comment[end..].trim_start().starts_with(':') {
                    TokenKind::Name
                } else {
                    TokenKind::Literal
                }
            }
            b'-' | b'0'..=b'9' | b't' | b'f' | b'n' => {
                end += bytes[end..]
                    .iter()
                    .take_while(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'+' | b'-')
                    })
                    .count();
                TokenKind::Literal
            }
            _ => continue,
        };
        tokens.push(Token {
            bytes: comment_start + start..comment_start + end,
            kind,
        });
    }
    tokens
}
