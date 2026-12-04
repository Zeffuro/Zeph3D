use zeph_render::ANIMATION_COMPONENT_ID;

use super::super::{TokenKind, lexical};
use super::{Argument, id_char, referenced::trailing_literal};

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

pub(super) fn component_literal(source: &str, quote_at: usize, colon: usize) -> Option<()> {
    let mut code = tokens(source).skip_while(|token| token.at < colon);
    for (offset, text) in [(Some(colon), ":"), (None, "component"), (None, "(")] {
        let token = code.next()?;
        if token.text != text || offset.is_some_and(|offset| token.at != offset) {
            return None;
        }
    }
    literal_at(&mut code, quote_at).map(|_| ())
}

pub(super) fn assigned_field(receiver: &str) -> Option<&str> {
    if let Some((head, name)) = receiver.strip_suffix(']').and_then(|head| {
        let (head, name) = trailing_literal(head.trim_end(), true)?;
        Some((head.strip_suffix('[')?.trim_end(), name))
    }) {
        let prefix = super::unqualified_prefix(head, "entities")?;
        return (!prefix.trim_end().ends_with(['.', ':'])).then_some(name);
    }
    let (head, name) = receiver.rsplit_once('.')?;
    let name = name.trim();
    let prefix = super::unqualified_prefix(head.trim_end(), "entities")?;
    (identifier(name) && !prefix.trim_end().ends_with(['.', ':'])).then_some(name)
}

pub(super) fn animation_member<'a>(
    source: &'a str,
    before: &'a str,
    after: &'a str,
) -> Option<Argument<'a>> {
    let ident = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
    let field = before.trim_end_matches(ident);
    let (receiver, at, range, bracket) = if let Some(receiver) = field.trim_end().strip_suffix('.')
    {
        let stop = source.len() - after.trim_start_matches(ident).len();
        (
            receiver.trim_end(),
            receiver.len(),
            field.len()..stop,
            false,
        )
    } else {
        let quote = before.trim_end_matches(id_char);
        if !quote.ends_with(['\'', '"']) {
            return None;
        }
        let receiver = quote[..quote.len() - 1].trim_end().strip_suffix('[')?;
        let stop = source.len() - after.trim_start_matches(id_char).len();
        (receiver.trim_end(), receiver.len(), quote.len()..stop, true)
    };
    let assigned_field = if let Some(head) = receiver.strip_suffix(')') {
        let (call, component) = trailing_literal(head.trim_end(), true)?;
        let target = call
            .strip_suffix('(')?
            .trim_end()
            .strip_suffix("component")?;
        let target = target.trim_end().strip_suffix(':')?;
        let quote_at = call.len() + (head[call.len()..].find(['\'', '"'])?);
        component_literal(source, quote_at, target.len())?;
        if component != ANIMATION_COMPONENT_ID {
            return None;
        }
        assigned_field(target.trim_end())
    } else {
        let name = &receiver[receiver.trim_end_matches(ident).len()..];
        if !identifier(name) {
            return None;
        }
        animation_alias(source, receiver.len() - name.len(), name)?
    };
    let mut code = tokens(source).peekable();
    let mut depth = 0;
    while let Some(token) = code.next_if(|token| token.at < at) {
        depth = grouping_depth(depth, token.text);
    }
    let separator = code.next()?;
    if separator.at != at || separator.text != if bracket { "[" } else { "." } {
        return None;
    }
    let next = if bracket {
        let quote = literal_at(&mut code, range.start - 1)?;
        if quote.end() == range.end {
            None
        } else {
            if quote.end() != range.end + 1 {
                return None;
            }
            match code.next().map(|token| token.text) {
                Some("]") => code.next(),
                None => None,
                _ => return None,
            }
        }
    } else {
        code.find(|token| token.at >= range.end)
    };
    Some(Argument {
        component: Some(ANIMATION_COMPONENT_ID),
        range,
        write: is_write(next, code, depth),
        dot: (!bracket).then_some(at),
        text_fields: None,
        entity_refs: false,
        referenced: true,
        assigned_field,
    })
}

fn animation_alias<'a>(
    source: &'a str,
    receiver_at: usize,
    alias: &str,
) -> Option<Option<&'a str>> {
    if !source[..receiver_at].contains(ANIMATION_COMPONENT_ID) {
        return None;
    }
    let mut code = tokens(source)
        .take_while(|token| token.at < receiver_at)
        .peekable();
    let mut binding = None;
    while let Some(token) = code.next() {
        if token.text == "local" && code.next_if(|token| token.text == alias).is_some() {
            binding = None;
            if code.next_if(|token| token.text == "=").is_none() {
                continue;
            }
            let asserted = code.next_if(|token| token.text == "assert").is_some();
            if asserted && code.next_if(|token| token.text == "(").is_none() {
                continue;
            }
            let Some(target) = code.next().filter(|token| identifier(token.text)) else {
                continue;
            };
            let mut receiver_end = target.end();
            if code.next_if(|token| token.text == ".").is_some() {
                let Some(field) = code.next().filter(|token| identifier(token.text)) else {
                    continue;
                };
                receiver_end = field.end();
            }
            if [":", "component", "("]
                .into_iter()
                .any(|expected| code.next().is_none_or(|token| token.text != expected))
            {
                continue;
            }
            let Some(literal) = code.next().filter(|token| token.literal) else {
                continue;
            };
            let Some((prefix, component)) = trailing_literal(literal.text, true) else {
                continue;
            };
            if prefix.is_empty()
                && component == ANIMATION_COMPONENT_ID
                && code.next_if(|token| token.text == ")").is_some()
                && (!asserted || code.next_if(|token| token.text == ")").is_some())
            {
                binding = Some(assigned_field(&source[target.at..receiver_end]));
            }
        } else if token.text == alias && code.peek().is_some_and(|token| token.text == "=") {
            binding = None;
        }
    }
    binding
}
