use std::ops::Range;

use super::Language;
use crate::editor::script_editor::language::view::lexical::syntax_spans;

#[derive(Default)]
pub(super) struct Records {
    pub(super) aliases: Vec<Record>,
    pub(super) constructors: Vec<Record>,
    pub(super) literals: Vec<Record>,
    pub(super) indirect: Vec<Indirect>,
}

pub(super) struct Record {
    pub(super) anchor: usize,
    pub(super) body: usize,
    pub(super) old: Vec<Range<usize>>,
    pub(super) conflicts: bool,
    pub(super) computed_keys: bool,
}

pub(super) struct Indirect {
    pub(super) annotation: usize,
    pub(super) value: usize,
}

pub(super) struct Token<'a> {
    pub(super) text: &'a str,
    pub(super) span: Range<usize>,
    pub(super) close: Option<usize>,
}

pub(super) struct TypedLocal {
    pub(super) binding: usize,
    pub(super) annotation: usize,
    pub(super) constructor: Option<Record>,
    pub(super) value: Option<usize>,
}

pub(super) fn scan(text: &str, old: &str, new: &str) -> Records {
    let tokens = tokens(text);
    let mut records = Records::default();
    for (index, token) in tokens.iter().enumerate() {
        let rest = &tokens[index + 1..];
        match (token.text, rest) {
            ("type", [name, ..]) if Language::valid_luau_rename_name(name.text) => {
                if let Some(mut record) = record(text, &rest[1..], token.span.start, true, old, new)
                {
                    if let Some(export) = export_start(text, &tokens, index) {
                        record.anchor = export;
                    }
                    records.aliases.push(record);
                }
            }
            ("local" | "const", [binding, rest @ ..])
                if Language::valid_luau_rename_name(binding.text) =>
            {
                if let Some(local) = typed_local(text, &tokens[index..], (old, new)) {
                    if let Some(record) = local.constructor {
                        records.constructors.push(record);
                    } else if let Some(value) = local.value {
                        records.indirect.push(Indirect {
                            annotation: local.annotation,
                            value,
                        });
                    }
                    continue;
                }
                if let Some(record) = record(text, rest, binding.span.start, false, old, new)
                    && (!record.old.is_empty() || record.conflicts)
                {
                    records.literals.push(record);
                }
            }
            _ => {}
        }
    }
    records
}

pub(super) fn named_type(tokens: &[Token<'_>]) -> Option<(usize, usize)> {
    let first = tokens.first()?;
    let index = if tokens.get(1).is_some_and(|token| token.text == ".") {
        2
    } else {
        0
    };
    let name = tokens.get(index)?;
    (Language::valid_luau_rename_name(first.text)
        && Language::valid_luau_rename_name(name.text)
        && first.text != "typeof")
        .then_some((name.span.start, index + 1))
}

pub(super) fn proven_local(text: &str, keyword: &Token<'_>) -> bool {
    match keyword.text {
        "local" => true,
        "const" => {
            // The soft keyword can also be the last value of a preceding statement.
            let mut draft = text.to_owned();
            draft.replace_range(keyword.span.clone(), "local");
            zeph_luau::authoring::check_syntax(&draft).is_ok()
        }
        _ => false,
    }
}

pub(super) fn typed_local(
    text: &str,
    tokens: &[Token<'_>],
    names: (&str, &str),
) -> Option<TypedLocal> {
    let [local, binding, colon, tail @ ..] = tokens else {
        return None;
    };
    if !matches!(local.text, "local" | "const")
        || !Language::valid_luau_rename_name(binding.text)
        || colon.text != ":"
    {
        return None;
    }
    let (annotation, consumed) = named_type(tail)?;
    let after_name = &tail[consumed..];
    Some(TypedLocal {
        binding: binding.span.start,
        annotation,
        constructor: record(text, after_name, annotation, false, names.0, names.1),
        value: indirect_value(after_name),
    })
}

pub(super) fn indirect_value(after_name: &[Token<'_>]) -> Option<usize> {
    let tail = if after_name.first()?.text == "<" {
        after_angles(after_name, 0)?
    } else {
        0
    };
    let [equals, value, rest @ ..] = &after_name[tail..] else {
        return None;
    };
    (equals.text == "="
        && Language::valid_luau_rename_name(value.text)
        && !matches!(
            rest.first().map(|token| token.text),
            Some(
                "(" | "{"
                    | "["
                    | "."
                    | ":"
                    | ","
                    | "+"
                    | "-"
                    | "*"
                    | "/"
                    | "%"
                    | "^"
                    | ".."
                    | "<"
                    | ">"
                    | "="
                    | "~"
                    | "and"
                    | "or"
            )
        )
        && !rest
            .first()
            .is_some_and(|token| token.text.starts_with(['\'', '"', '`', '['])))
    .then_some(value.span.start)
}

pub(super) fn tokens(text: &str) -> Vec<Token<'_>> {
    let mut groups = Vec::new();
    let mut tokens: Vec<Token<'_>> = Vec::new();
    for span in syntax_spans(text) {
        let token = &text[span.clone()];
        let index = tokens.len();
        let closer = match token {
            "(" => Some(")"),
            "[" => Some("]"),
            "{" => Some("}"),
            _ if token.starts_with('`') && token.ends_with('{') => Some("`"),
            _ => None,
        };
        if let Some(closer) = closer {
            groups.push((index, closer));
        } else if let Some(&(open, closer)) = groups.last()
            && (token == closer
                || (closer == "`" && token.starts_with('}') && token.ends_with('`')))
        {
            groups.pop();
            tokens[open].close = Some(index - open);
        }
        tokens.push(Token {
            text: token,
            span,
            close: None,
        });
    }
    tokens
}

pub(super) fn export_start(text: &str, tokens: &[Token<'_>], index: usize) -> Option<usize> {
    let export = tokens.get(index.checked_sub(1)?)?;
    if export.text != "export" {
        return None;
    }
    // A previous statement can end in an identifier named export.
    let mut separated = text.to_owned();
    separated.insert(export.span.end, ';');
    zeph_luau::authoring::check_syntax(&separated)
        .is_err()
        .then_some(export.span.start)
}

fn record(
    text: &str,
    after_name: &[Token<'_>],
    anchor: usize,
    alias: bool,
    old: &str,
    new: &str,
) -> Option<Record> {
    let name_end = if after_name.first()?.text == "<" {
        after_angles(after_name, 0)?
    } else {
        0
    };
    let [equals, initializer @ ..] = &after_name[name_end..] else {
        return None;
    };
    if equals.text != "=" {
        return None;
    }
    let wrappers = if alias {
        0
    } else {
        initializer
            .iter()
            .take_while(|token| token.text == "(")
            .count()
    };
    let body_start = name_end + 1 + wrappers;
    let open = after_name.get(body_start)?;
    if open.text != "{" {
        return None;
    }
    let body_end = body_start + open.close?;
    if initializer[..wrappers]
        .iter()
        .enumerate()
        .any(|(index, token)| {
            token.close.map(|size| name_end + 1 + index + size) != Some(body_end + wrappers - index)
        })
    {
        return None;
    }
    let next = after_name
        .get(body_end + wrappers + 1)
        .map(|token| token.text);
    if alias {
        if matches!(next, Some("&" | "|" | "?")) {
            return None;
        }
    } else if matches!(
        next,
        Some(
            ":" | ","
                | "."
                | "["
                | "("
                | "{"
                | "+"
                | "-"
                | "*"
                | "/"
                | "%"
                | "^"
                | ".."
                | "<"
                | ">"
                | "="
                | "~"
                | "and"
                | "or"
        )
    ) || next.is_some_and(|token| token.starts_with(['\'', '"', '`', '[']))
    {
        return None;
    }
    fields(
        text,
        &after_name[body_start..=body_end],
        anchor,
        alias,
        old,
        new,
    )
}

pub(super) fn literal_end(tokens: &[Token<'_>]) -> Option<usize> {
    let wrappers = tokens.iter().take_while(|token| token.text == "(").count();
    let open = tokens.get(wrappers)?;
    if open.text != "{" {
        return None;
    }
    let close = wrappers + open.close?;
    for (index, token) in tokens[..wrappers].iter().enumerate() {
        if token.close.map(|size| index + size) != Some(close + wrappers - index) {
            return None;
        }
    }
    Some(close + wrappers + 1)
}

pub(super) fn literal(text: &str, tokens: &[Token<'_>], old: &str, new: &str) -> Option<Record> {
    literal_record(text, tokens, old, new)
        .filter(|record| !record.old.is_empty() || record.conflicts)
}

pub(super) fn literal_record(
    text: &str,
    tokens: &[Token<'_>],
    old: &str,
    new: &str,
) -> Option<Record> {
    if literal_end(tokens)? != tokens.len() {
        return None;
    }
    let open = tokens.iter().position(|token| token.text == "{")?;
    let close = open + tokens[open].close?;
    fields(
        text,
        &tokens[open..=close],
        tokens[open].span.start,
        false,
        old,
        new,
    )
}

fn fields(
    text: &str,
    table: &[Token<'_>],
    anchor: usize,
    alias: bool,
    old: &str,
    new: &str,
) -> Option<Record> {
    let body = &table[1..table.len() - 1];
    let body_span = table[0].span.start..table.last()?.span.end;
    let mut record = Record {
        anchor,
        body: body_span.start,
        old: Vec::new(),
        conflicts: false,
        computed_keys: false,
    };
    let delimiter = if alias { ":" } else { "=" };
    let mut index = 0;
    let mut field_start = true;
    let mut passed_function = false;
    while let Some(token) = body.get(index) {
        if !alias
            && field_start
            && token.text == "["
            && let Some(close) = token.close
            && body
                .get(index + close + 1)
                .is_some_and(|next| next.text == "=")
        {
            record.computed_keys |= close != 2 || !body[index + 1].text.starts_with(['\'', '"']);
        }
        if field_start
            && let Some((field, quoted)) = field(&body[index..], delimiter, old, new)
            && (quoted || !passed_function || prove_field(text, &body_span, &field))
        {
            if spelling_matches(&text[field.clone()], old) {
                record.old.push(field);
            } else {
                record.conflicts = true;
            }
        }
        field_start = matches!(token.text, "," | ";");
        passed_function |= !alias && token.text == "function";
        index = if alias && token.text == "<" {
            after_angles(body, index)?
        } else {
            index + token.close.unwrap_or(0) + 1
        };
    }
    Some(record)
}

fn field(
    mut tokens: &[Token<'_>],
    delimiter: &str,
    old: &str,
    new: &str,
) -> Option<(Range<usize>, bool)> {
    if delimiter == ":"
        && let [modifier, name, ..] = tokens
        && matches!(modifier.text, "read" | "write")
        && name.text != delimiter
    {
        tokens = &tokens[1..];
    }
    let (name, separator, after, quoted) = match tokens {
        [open, name, close, separator, after @ ..] if open.text == "[" && close.text == "]" => {
            (name, separator, after, true)
        }
        [name, separator, after @ ..] if name.text == old || name.text == new => {
            (name, separator, after, false)
        }
        _ => return None,
    };
    if separator.text != delimiter
        || (delimiter == "=" && after.first().is_some_and(|token| token.text == "="))
    {
        return None;
    }
    if !quoted {
        return Some((name.span.clone(), false));
    }
    let quote = name.text.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    let content = name.text.strip_prefix(quote)?.strip_suffix(quote)?;
    (spelling_matches(content, old) || spelling_matches(content, new))
        .then(|| (name.span.start + 1..name.span.end - 1, true))
}

pub(super) fn spelling_matches(spelling: &str, name: &str) -> bool {
    if spelling == name {
        return true;
    }
    if !spelling.contains('\\') {
        return false;
    }
    let mut bytes = spelling.bytes().peekable();
    let mut expected = name.bytes();
    while let Some(byte) = bytes.next() {
        let value = if byte == b'\\' {
            match bytes.next() {
                Some(b'z') => {
                    while bytes.next_if(u8::is_ascii_whitespace).is_some() {}
                    continue;
                }
                Some(b'x') => {
                    let Some(hex) = bytes.next().zip(bytes.next()) else {
                        return false;
                    };
                    let (Some(high), Some(low)) =
                        ((hex.0 as char).to_digit(16), (hex.1 as char).to_digit(16))
                    else {
                        return false;
                    };
                    (high * 16 + low) as u8
                }
                Some(first @ b'0'..=b'9') => {
                    let mut decimal = u16::from(first - b'0');
                    for _ in 0..2 {
                        let Some(digit) = bytes.next_if(u8::is_ascii_digit) else {
                            break;
                        };
                        decimal = decimal * 10 + u16::from(digit - b'0');
                    }
                    let Ok(value) = u8::try_from(decimal) else {
                        return false;
                    };
                    value
                }
                Some(b'u') => {
                    if bytes.next() != Some(b'{') {
                        return false;
                    }
                    let mut unicode = 0;
                    while let Some(hex) = bytes.next_if(u8::is_ascii_hexdigit) {
                        unicode = unicode * 16 + (hex as char).to_digit(16).unwrap_or_default();
                        if unicode > 127 {
                            return false;
                        }
                    }
                    if bytes.next() != Some(b'}') {
                        return false;
                    }
                    unicode as u8
                }
                _ => return false,
            }
        } else {
            byte
        };
        if expected.next() != Some(value) {
            return false;
        }
    }
    expected.next().is_none()
}

fn prove_field(text: &str, body: &Range<usize>, field: &Range<usize>) -> bool {
    // A name after a comma or semicolon can belong to a nested function statement.
    let draft = format!(
        "return {}[\"{}\"]{}",
        &text[body.start..field.start],
        &text[field.clone()],
        &text[field.end..body.end],
    );
    zeph_luau::authoring::check_syntax(&draft).is_ok()
}

pub(super) fn after_angles(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    let mut depth = 1;
    let mut index = open + 1;
    while let Some(token) = tokens.get(index) {
        match token.text {
            "<" => depth += 1,
            ">" => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += token.close.unwrap_or(0) + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luau_typed_records_match_direct_fields_and_annotation_anchors() {
        let text = r#"
export type Record<T = typeof(1 < 2)> = {
    read old: T?,
    ["new"]: Pair<T, { old: T }>,
    nested: { old: T },
}
local item: Record<number> = {
    nested = { ["old"] = 2 },
    callback = function()
        local a, old = 1, 2
        a = 0; old = 3
    end,
    old == 5,
    ["old"] = 7,
}
local value = export
type Other = { write old: string }
type Intersection = { old: number } & Other
type Optional = { old: number }?
local alternate: Record<number> = {} or item
local unrelated = { old = 1 }
"#;
        let records = scan(text, "old", "new");
        let [record, other] = &records.aliases[..] else {
            panic!("expected two direct record aliases");
        };
        assert_eq!(record.anchor, text.find("export type Record").unwrap());
        let key = text.find("old: T?").unwrap();
        assert_eq!(record.old.as_slice(), std::slice::from_ref(&(key..key + 3)));
        assert!(record.conflicts);
        assert_eq!(other.anchor, text.find("type Other").unwrap());
        assert_eq!(other.old.len(), 1);
        assert!(!other.conflicts);

        let [constructor] = &records.constructors[..] else {
            panic!("expected one direct record constructor");
        };
        let key = text.find("\"old\"] = 7").unwrap() + 1;
        assert_eq!(constructor.anchor, text.find("Record<number>").unwrap());
        assert_eq!(
            constructor.old.as_slice(),
            std::slice::from_ref(&(key..key + 3))
        );
        assert!(!constructor.conflicts);
    }

    #[test]
    fn luau_typed_records_skip_interpolations_and_nested_assignments() {
        let text = r#"
local item: Record = {
    label = `{if true then {old = 1} else {old = 2}}`,
    callback = function()
        local a, new = 1, 2
        a = 0; new = 3
    end,
    old = 7,
}
local other: Record = { ["\x6eew"] = 8 }
"#;
        let records = scan(text, "old", "new");
        let [item, other] = &records.constructors[..] else {
            panic!("expected two direct record constructors");
        };
        let key = text.find("old = 7").unwrap();
        assert_eq!(item.old.as_slice(), std::slice::from_ref(&(key..key + 3)));
        assert!(!item.conflicts);
        assert!(other.old.is_empty());
        assert!(other.conflicts);
    }
}
