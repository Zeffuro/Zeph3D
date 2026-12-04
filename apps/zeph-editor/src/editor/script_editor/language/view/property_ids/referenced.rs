use zeph_render::ANIMATION_COMPONENT_ID;

use super::{Argument, TokenKind, id_char, luau, rust_lexical};

pub(super) fn argument<'a>(
    source: &'a str,
    before: &'a str,
    after: &'a str,
    is_luau: bool,
) -> Option<Argument<'a>> {
    if is_luau && let Some(member) = luau::animation_member(source, before, after) {
        return Some(member);
    }
    let open = before.trim_end_matches(id_char);
    let quote = open.chars().next_back()?;
    if quote != '"' && !(is_luau && quote == '\'') {
        return None;
    }
    let quote_at = open.len() - 1;
    let head = open[..quote_at].trim_end();
    let (call, component) = if !is_luau && let Some(previous) = head.strip_suffix(',') {
        let (call, component) = trailing_literal(previous.trim_end(), false)?;
        if component != ANIMATION_COMPONENT_ID {
            return None;
        }
        (call, Some(ANIMATION_COMPONENT_ID))
    } else {
        (head, None)
    };
    let call = call.strip_suffix('(')?.trim_end();
    let assigned_field = if is_luau {
        let receiver = call
            .strip_suffix("component")?
            .trim_end()
            .strip_suffix(':')?;
        luau::component_literal(source, quote_at, receiver.len())?;
        luau::assigned_field(receiver.trim_end())
    } else {
        let receiver = call.strip_suffix("field")?.trim_end().strip_suffix('.')?;
        let lexes = rust_lexical::tokens(source)
            .take_while(|token| token.bytes.start <= quote_at)
            .any(|token| token.kind == TokenKind::Literal && token.bytes.start == quote_at);
        if !lexes {
            return None;
        }
        rust_assigned_field(receiver.trim_end())
    };
    let rest = after.trim_start_matches(id_char);
    Some(Argument {
        component,
        range: (quote_at + 1)..(source.len() - rest.len()),
        write: false,
        dot: None,
        text_fields: None,
        entity_refs: false,
        referenced: true,
        assigned_field,
    })
}

pub(super) fn trailing_literal(input: &str, is_luau: bool) -> Option<(&str, &str)> {
    let quote = input.chars().next_back()?;
    if quote != '"' && !(is_luau && quote == '\'') {
        return None;
    }
    let (prefix, field) = input[..input.len() - 1].rsplit_once(quote)?;
    (!field.is_empty() && field.chars().all(id_char)).then_some((prefix.trim_end(), field))
}

fn rust_assigned_field(receiver: &str) -> Option<&str> {
    let receiver = receiver.strip_suffix('?')?.trim_end().strip_suffix(')')?;
    let (call, name) = trailing_literal(receiver.trim_end(), false)?;
    let prefix = call
        .strip_suffix('(')?
        .trim_end()
        .strip_suffix("entities::get")?;
    (!super::ends_in_identifier(prefix)).then_some(name)
}
