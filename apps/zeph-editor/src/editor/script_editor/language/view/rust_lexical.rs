use super::{Token, TokenKind};

pub(super) fn tokens(source: &str) -> impl Iterator<Item = Token> + '_ {
    let bytes = source.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || {
        while let Some(&first) = bytes.get(at) {
            let start = at;
            at += 1;
            let kind = match first {
                b'/' if bytes.get(at) == Some(&b'/') => {
                    at += bytes[at..]
                        .iter()
                        .take_while(|&&byte| byte != b'\n')
                        .count();
                    TokenKind::Comment
                }
                b'/' if bytes.get(at) == Some(&b'*') => {
                    at = block_comment(bytes, start);
                    TokenKind::Comment
                }
                b'"' => {
                    at = quoted(bytes, at);
                    TokenKind::Literal
                }
                b'\'' => {
                    let Some(end) = character_end(&source[at..]) else {
                        continue;
                    };
                    at += end;
                    TokenKind::Literal
                }
                b'r' if raw_string(bytes, at).is_some() => {
                    at = raw_string(bytes, at).unwrap();
                    TokenKind::Literal
                }
                b'b' | b'c'
                    if bytes.get(at) == Some(&b'r') && raw_string(bytes, at + 1).is_some() =>
                {
                    at = raw_string(bytes, at + 1).unwrap();
                    TokenKind::Literal
                }
                b'0'..=b'9' => {
                    while bytes.get(at).is_some_and(|byte| {
                        byte.is_ascii_alphanumeric()
                            || *byte == b'_'
                            || (*byte == b'.' && bytes.get(at + 1).is_some_and(u8::is_ascii_digit))
                    }) {
                        at += 1;
                    }
                    TokenKind::Literal
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                    while bytes
                        .get(at)
                        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                    {
                        at += 1;
                    }
                    let Some(kind) = word(&source[start..at]) else {
                        continue;
                    };
                    kind
                }
                _ => continue,
            };
            return Some(Token {
                bytes: start..at,
                kind,
            });
        }
        None
    })
}

fn character_end(source: &str) -> Option<usize> {
    let remaining = if let Some(escape) = source.strip_prefix('\\') {
        if let Some(value) = escape.strip_prefix("u{") {
            value.split_once('}')?.1
        } else if let Some(value) = escape.strip_prefix('x') {
            value.get(2..)?
        } else {
            escape.get(escape.chars().next()?.len_utf8()..)?
        }
    } else {
        let character = source.chars().next()?;
        if matches!(character, '\n' | '\r' | '\'') {
            return None;
        }
        source.get(character.len_utf8()..)?
    };
    remaining
        .starts_with('\'')
        .then_some(source.len() - remaining.len() + 1)
}

fn word(value: &str) -> Option<TokenKind> {
    Some(match value {
        "as" | "async" | "await" | "break" | "const" | "continue" | "crate" | "dyn" | "else"
        | "enum" | "extern" | "fn" | "for" | "if" | "impl" | "in" | "let" | "loop" | "match"
        | "mod" | "move" | "mut" | "pub" | "ref" | "return" | "self" | "static" | "struct"
        | "super" | "trait" | "type" | "unsafe" | "use" | "where" | "while" => TokenKind::Keyword,
        "false" | "true" => TokenKind::Literal,
        "bool" | "char" | "f32" | "f64" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize"
        | "Self" | "str" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize" => TokenKind::Type,
        _ => return None,
    })
}

fn block_comment(bytes: &[u8], start: usize) -> usize {
    let mut depth = 1;
    let mut at = start + 2;
    while at < bytes.len() && depth > 0 {
        match bytes.get(at..at + 2) {
            Some(b"/*") => {
                depth += 1;
                at += 2;
            }
            Some(b"*/") => {
                depth -= 1;
                at += 2;
            }
            _ => at += 1,
        }
    }
    at
}

fn quoted(bytes: &[u8], mut at: usize) -> usize {
    while let Some(&byte) = bytes.get(at) {
        at += 1;
        match byte {
            b'"' => break,
            b'\\' if at < bytes.len() => at += 1,
            _ => {}
        }
    }
    at
}

fn raw_string(bytes: &[u8], after_r: usize) -> Option<usize> {
    let hashes = bytes[after_r..]
        .iter()
        .take_while(|&&byte| byte == b'#')
        .count();
    let opening = after_r + hashes;
    if bytes.get(opening) != Some(&b'"') {
        return None;
    }
    let end = (opening + 1..bytes.len()).find_map(|index| {
        (bytes[index] == b'"'
            && bytes
                .get(index + 1..index + 1 + hashes)
                .is_some_and(|suffix| suffix.iter().all(|&byte| byte == b'#')))
        .then_some(index + 1 + hashes)
    });
    Some(end.unwrap_or(bytes.len()))
}
