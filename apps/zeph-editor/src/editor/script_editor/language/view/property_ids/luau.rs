use super::super::{TokenKind, lexical};

pub(super) enum Access {
    Dot { field_end: usize },
    Bracket { quote_at: usize, field_end: usize },
    Call { quote_at: usize },
}

pub(super) fn access(source: &str, at: usize, name: &str, access: Access) -> Option<bool> {
    let mut code = tokens(source);
    let mut previous = "";
    let mut depth = 0usize;
    let mut binding = Binding::Code;
    loop {
        let token = code.next()?;
        if token.at >= at {
            if token.at != at || token.text != name || matches!(previous, "." | ":" | "::") {
                return None;
            }
            break;
        }
        if binding.shadows(token.text, depth, name) {
            return None;
        }
        depth = grouping_depth(depth, token.text);
        previous = token.text;
    }

    match access {
        Access::Dot { field_end } => {
            code.next().filter(|token| token.text == ".")?;
            Some(is_write(
                code.find(|token| token.at >= field_end),
                code,
                depth,
            ))
        }
        Access::Bracket {
            quote_at,
            field_end,
        } => {
            let quote = literal_at(&mut code, quote_at)?;
            if quote.end() == field_end {
                return Some(false);
            }
            if quote.end() != field_end + 1 {
                return None;
            }
            match code.next().map(|token| token.text) {
                Some("]") => Some(is_write(code.next(), code, depth)),
                None => Some(false),
                _ => None,
            }
        }
        Access::Call { quote_at } => literal_at(&mut code, quote_at).map(|_| false),
    }
}

fn literal_at<'a>(code: &mut impl Iterator<Item = Token<'a>>, at: usize) -> Option<Token<'a>> {
    code.find(|token| token.at >= at)
        .filter(|token| token.at == at && token.literal)
}

fn is_write<'a>(
    next: Option<Token<'a>>,
    mut code: impl Iterator<Item = Token<'a>>,
    depth: usize,
) -> bool {
    match next.map(|token| token.text) {
        Some("=" | "+=" | "-=" | "*=" | "/=" | "//=" | "%=" | "^=" | "..=") => true,
        Some(",") if depth == 0 => loop {
            if !code
                .next()
                .is_some_and(|token| !token.literal && identifier(token.text))
            {
                return false;
            }
            loop {
                match code.next().map(|token| token.text) {
                    Some("=") => return true,
                    Some(",") => break,
                    Some(".") if code.next().is_some_and(|token| identifier(token.text)) => (),
                    Some("[") => {
                        let mut index = 1;
                        for token in code.by_ref() {
                            index = grouping_depth(index, token.text);
                            if index == 0 {
                                break;
                            }
                        }
                    }
                    _ => return false,
                }
            }
        },
        _ => false,
    }
}

fn identifier(text: &str) -> bool {
    text.as_bytes()
        .first()
        .is_some_and(|&byte| name_start(byte))
        && !lexical::reserved_word(text)
}

fn grouping_depth(depth: usize, text: &str) -> usize {
    match text {
        "(" | "[" | "{" => depth + 1,
        ")" | "]" | "}" => depth.saturating_sub(1),
        _ => depth,
    }
}

// Use ordinary LSP help if a preceding binding might own the name.
enum Binding {
    Code,
    Name,
    AfterName,
    Annotation(usize),
    LocalFunction,
    Function,
    Parameters { depth: usize, name: bool },
}

impl Binding {
    fn shadows(&mut self, token: &str, depth: usize, name: &str) -> bool {
        if token == name
            && matches!(
                *self,
                Self::Name | Self::LocalFunction | Self::Parameters { name: true, .. }
            )
        {
            return true;
        }
        *self = match *self {
            Self::Name if token == "function" => Self::LocalFunction,
            Self::Name if identifier(token) => Self::AfterName,
            Self::AfterName if token == "," => Self::Name,
            Self::AfterName if token == ":" => Self::Annotation(depth),
            Self::Annotation(level) if level == depth && token == "," => Self::Name,
            Self::Annotation(level)
                if level != depth
                    || !matches!(
                        token,
                        "=" | "in" | "do" | ";" | "end" | "local" | "for" | "function" | "return"
                    ) =>
            {
                Self::Annotation(level)
            }
            Self::LocalFunction => Self::Function,
            Self::Function if token == "(" => Self::Parameters {
                depth: depth + 1,
                name: true,
            },
            Self::Function if identifier(token) || matches!(token, "." | ":" | "<" | ">" | ",") => {
                Self::Function
            }
            Self::Parameters { depth: level, .. } if depth == level && token == ")" => Self::Code,
            Self::Parameters { depth: level, .. } => Self::Parameters {
                depth: level,
                name: depth == level && token == ",",
            },
            _ => match token {
                "local" | "for" => Self::Name,
                "function" => Self::Function,
                _ => Self::Code,
            },
        };
        false
    }
}

struct Token<'a> {
    at: usize,
    text: &'a str,
    literal: bool,
}

impl Token<'_> {
    fn end(&self) -> usize {
        self.at + self.text.len()
    }
}

fn tokens(source: &str) -> impl Iterator<Item = Token<'_>> {
    let mut syntax = lexical::tokens(source).peekable();
    let mut at = 0;
    std::iter::from_fn(move || {
        while let Some(&first) = source.as_bytes().get(at) {
            let start = at;
            if let Some(token) = syntax.next_if(|token| token.bytes.start == start) {
                at = token.bytes.end;
                if token.kind == TokenKind::Comment {
                    continue;
                }
                return Some(Token {
                    at: start,
                    text: &source[start..at],
                    literal: token.kind == TokenKind::Literal,
                });
            }
            if first.is_ascii_whitespace() {
                at += 1;
                continue;
            }
            at += match &source.as_bytes()[at..] {
                [b'.', b'.', b'=' | b'.', ..] | [b'/', b'/', b'=', ..] => 3,
                [b'.', b'.', ..] | [b':', b':', ..] | [b'/', b'/', ..] => 2,
                [
                    b'=' | b'~' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%' | b'^',
                    b'=',
                    ..,
                ] => 2,
                [start, rest @ ..] if name_start(*start) => {
                    1 + rest
                        .iter()
                        .take_while(|&&byte| name_start(byte) || byte.is_ascii_digit())
                        .count()
                }
                _ => source[at..].chars().next()?.len_utf8(),
            };
            return Some(Token {
                at: start,
                text: &source[start..at],
                literal: false,
            });
        }
        None
    })
}

fn name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}
