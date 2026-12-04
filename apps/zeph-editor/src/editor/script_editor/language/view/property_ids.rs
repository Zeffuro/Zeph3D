use std::ops::Range;

use zeph_render::script_properties::RUNTIME_COMPONENT_ID;

use super::{TokenKind, rust_lexical};

mod luau;
mod referenced;

#[cfg(test)]
mod tests;

pub(super) struct Argument<'a> {
    pub component: Option<&'a str>,
    pub range: Range<usize>,
    pub write: bool,
    pub dot: Option<usize>,
    pub text_fields: Option<bool>,
    pub entity_refs: bool,
    pub referenced: bool,
    pub assigned_field: Option<&'a str>,
}

fn id_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '/' | '_' | '-')
}

pub(super) fn argument(source: &str, caret: usize, luau: bool) -> Option<Argument<'_>> {
    let before = source.get(..caret)?;
    let after = source.get(caret..)?;
    if let Some(referenced) = referenced::argument(source, before, after, luau) {
        return Some(referenced);
    }
    if luau && let Some(member) = script_member(source, before, after) {
        return Some(member);
    }
    let open = before.trim_end_matches(id_char);
    let quote = open.chars().next_back()?;
    if quote != '"' && !(luau && quote == '\'') {
        return None;
    }
    let start = open.len();
    let left = open[..start - 1].trim_end();
    let (function, mut component) = if luau && left.ends_with('[') {
        (left.strip_suffix('[')?, Some(RUNTIME_COMPONENT_ID))
    } else if let Some(head) = left.strip_suffix(',') {
        let previous = head.trim_end();
        let delimiter = previous.chars().next_back()?;
        if delimiter != '"' && !(luau && delimiter == '\'') {
            return None;
        }
        let field_end = &previous[..previous.len() - 1];
        let (prefix, component) = field_end.rsplit_once(delimiter)?;
        if component.is_empty() || !component.chars().all(id_char) {
            return None;
        }
        (prefix.trim_end().strip_suffix('(')?, Some(component))
    } else {
        (left.strip_suffix('(')?, None)
    };
    let function = function.trim_end();
    let tail = after.trim_start_matches(id_char);
    let mut entity_refs = false;
    let (write, text_fields) = if luau {
        let bracket = left.ends_with('[');
        let name = if bracket && unqualified_prefix(function, "entities").is_some() {
            entity_refs = true;
            "entities"
        } else if bracket {
            "script"
        } else {
            "property"
        };
        let access = if bracket {
            luau::Access::Bracket {
                quote_at: start - 1,
                field_end: source.len() - tail.len(),
            }
        } else {
            luau::Access::Call {
                quote_at: start - 1,
            }
        };
        let prefix = unqualified_prefix(function, name)?;
        (luau::access(source, prefix.len(), name, access)?, None)
    } else {
        let (receiver, method) = function.rsplit_once("::")?;
        if !matches!(method, "get" | "set" | "get_text" | "set_text") {
            return None;
        }
        let prefix = if let Some(prefix) = receiver.strip_suffix("entity_properties") {
            prefix
        } else {
            if component.is_some() {
                return None;
            }
            component = Some(RUNTIME_COMPONENT_ID);
            if let Some(prefix) = receiver
                .strip_suffix("entities")
                .filter(|_| method == "get")
            {
                entity_refs = true;
                prefix
            } else {
                receiver.strip_suffix("props")?
            }
        };
        if ends_in_identifier(prefix)
            || !rust_lexical::tokens(source)
                .take_while(|t| t.bytes.start < start)
                .any(|t| t.kind == TokenKind::Literal && t.bytes.start == start - 1)
        {
            return None;
        }
        (
            method.starts_with("set"),
            (!entity_refs).then(|| method.ends_with("_text")),
        )
    };
    Some(Argument {
        component,
        range: start..source.len() - tail.len(),
        write,
        dot: None,
        text_fields,
        entity_refs,
        referenced: false,
        assigned_field: None,
    })
}

fn script_member(source: &str, before: &str, after: &str) -> Option<Argument<'static>> {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let left = before.trim_end_matches(ident);
    let receiver = left.trim_end().strip_suffix('.')?;
    let (name, prefix) = ["script", "entities"]
        .into_iter()
        .find_map(|name| Some((name, unqualified_prefix(receiver.trim_end(), name)?)))?;
    let tail = after.trim_start_matches(ident);
    let field_end = source.len() - tail.len();
    let write = luau::access(source, prefix.len(), name, luau::Access::Dot { field_end })?;
    Some(Argument {
        component: Some(RUNTIME_COMPONENT_ID),
        range: left.len()..field_end,
        write,
        dot: Some(receiver.len()),
        text_fields: None,
        entity_refs: name == "entities",
        referenced: false,
        assigned_field: None,
    })
}

fn unqualified_prefix<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    let prefix = head.strip_suffix(name)?;
    (!ends_in_identifier(prefix)).then_some(prefix)
}

fn ends_in_identifier(prefix: &str) -> bool {
    prefix.ends_with(|c: char| c.is_alphanumeric() || c == '_')
}
