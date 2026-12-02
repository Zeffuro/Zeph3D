use super::{Token, TokenKind};

pub(super) fn tokens(source: &str) -> impl Iterator<Item = Token> {
    let mut position = 0;
    std::iter::from_fn(move || {
        loop {
            let rest = source.get(position..)?;
            let first = rest.chars().next()?;
            let (length, kind) = if rest.starts_with("//") {
                (
                    rest.find('\n').unwrap_or(rest.len()),
                    Some(TokenKind::Comment),
                )
            } else if rest.starts_with("/*") {
                (end_comment(rest.as_bytes()), Some(TokenKind::Comment))
            } else if first.is_ascii_digit()
                || first == '.' && rest.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
            {
                let length = rest
                    .bytes()
                    .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_'))
                    .count();
                (length, Some(TokenKind::Literal))
            } else if first.is_alphabetic() || matches!(first, '_' | '@') {
                let end = first.len_utf8()
                    + rest[first.len_utf8()..]
                        .chars()
                        .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                        .map(char::len_utf8)
                        .sum::<usize>();
                (end, classify(&rest[..end], rest[end..].trim_start()))
            } else {
                (first.len_utf8(), None)
            };
            let start = position;
            position += length;
            if let Some(kind) = kind {
                return Some(Token {
                    bytes: start..position,
                    kind,
                });
            }
        }
    })
}

fn end_comment(bytes: &[u8]) -> usize {
    let mut depth = 1u32;
    let mut at = 2;
    while let Some(pair) = bytes.get(at..at + 2) {
        match pair {
            b"/*" => {
                depth += 1;
                at += 2;
            }
            b"*/" => {
                depth -= 1;
                at += 2;
                if depth == 0 {
                    return at;
                }
            }
            _ => at += 1,
        }
    }
    bytes.len()
}

fn classify(word: &str, following: &str) -> Option<TokenKind> {
    let kind = match word {
        "true" | "false" => TokenKind::Literal,
        "alias" | "break" | "case" | "const" | "const_assert" | "continue" | "continuing"
        | "default" | "diagnostic" | "discard" | "else" | "enable" | "fn" | "for" | "if"
        | "let" | "loop" | "override" | "requires" | "return" | "struct" | "switch" | "var"
        | "while" => TokenKind::Keyword,
        "array" | "bool" | "f16" | "f32" | "i32" | "u32" | "atomic" | "vec2" | "vec3" | "vec4"
        | "Surface" | "Params" => TokenKind::Type,
        _ if word.starts_with("vec") && word.len() == 5
            || word.starts_with("mat") && matches!(word.len(), 6 | 7) =>
        {
            TokenKind::Type
        }
        _ if word.starts_with('@') || following.starts_with('(') => TokenKind::Name,
        _ => return None,
    };
    Some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wgsl_highlights_surface_types_comments_and_calls() {
        let source = "/* outer /* nested */ */\nfn ink(input: Surface) -> vec3f { return mix(vec3f(0.5), input.color.rgb, 1.0); } // 雨";
        let tagged: Vec<_> = tokens(source)
            .map(|token| (&source[token.bytes], token.kind))
            .collect();
        assert!(tagged.contains(&("/* outer /* nested */ */", TokenKind::Comment)));
        assert!(tagged.contains(&("fn", TokenKind::Keyword)));
        assert!(tagged.contains(&("Surface", TokenKind::Type)));
        assert!(tagged.contains(&("vec3f", TokenKind::Type)));
        assert!(tagged.contains(&("mix", TokenKind::Name)));
        assert!(tagged.contains(&("0.5", TokenKind::Literal)));
        assert!(tagged.contains(&("// 雨", TokenKind::Comment)));
    }
}
