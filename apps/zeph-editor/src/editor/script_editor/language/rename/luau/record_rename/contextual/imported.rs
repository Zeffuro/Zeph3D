use std::collections::BTreeMap;

use super::super::super::typed_records::{literal_record, proven_local};
use super::{
    Context, Language, Range, Record, Result, Server, Source, Symbol, Token, Url, annotated_type,
    arguments, collect_signatures, definition, literal_end, return_ends, same_file, token_at,
    tokens, visit_returns,
};

pub(in super::super::super) struct ImportedFlow {
    pub(in super::super::super) annotation: usize,
    pub(in super::super::super) bindings: Vec<usize>,
    pub(in super::super::super) annotated_bindings: Vec<(usize, usize)>,
    pub(in super::super::super) constructors: Vec<Record>,
    pub(in super::super::super) result_calls: Vec<Range<usize>>,
    pub(in super::super::super) stable: bool,
}

impl ImportedFlow {
    fn new(annotation: usize, bindings: Vec<usize>) -> Self {
        Self {
            annotation,
            bindings,
            annotated_bindings: Vec::new(),
            constructors: Vec::new(),
            result_calls: Vec::new(),
            stable: true,
        }
    }

    fn add_literal(
        &mut self,
        text: &str,
        values: &[Token<'_>],
        names: (&str, &str),
    ) -> Option<usize> {
        let end = literal_end(values)?;
        let record = literal_record(text, &values[..end], names.0, names.1)?;
        self.constructors.push(record);
        Some(end)
    }
}

pub(in super::super::super) fn imported_flows(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    symbols: &[Symbol],
    names: (&str, &str),
    wanted: Option<&[usize]>,
) -> Result<Vec<ImportedFlow>> {
    let text = source.text();
    let tokens = tokens(text);
    let selected = |annotation| wanted.is_none_or(|wanted| wanted.contains(&annotation));
    let mut signatures = Vec::new();
    collect_signatures(symbols, source, &tokens, &mut signatures);
    let locals = initialized_locals(&tokens);
    let mut flows = Vec::new();
    for signature in signatures {
        let mut parameters: Vec<_> = signature
            .parameters
            .into_iter()
            .enumerate()
            .filter_map(|(slot, parameter)| {
                let annotation = parameter.annotation.filter(|&at| selected(at))?;
                Some((slot, ImportedFlow::new(annotation, vec![parameter.binding])))
            })
            .collect();
        let mut result = signature
            .result
            .filter(|(annotation, _)| selected(*annotation))
            .map(|(annotation, body)| {
                let mut flow = ImportedFlow::new(annotation, Vec::new());
                let complete = visit_returns(text, &tokens[body], |values| {
                    let end = flow.add_literal(text, values, names);
                    flow.stable &= end.is_some_and(|end| return_ends(values, end));
                });
                flow.stable &= complete && !flow.constructors.is_empty();
                flow
            });
        if parameters.is_empty() && result.is_none() {
            continue;
        }
        let callee = token_at(&tokens, signature.name).context("Invalid Luau function name")?;
        let position = source
            .position(signature.name)
            .context("Invalid Luau function position")?;
        let references = definition::request_references(server, uri, position)?;
        let mut stable = true;
        let mut declaration = false;
        let mut discarded = Vec::new();
        for reference in references {
            let Some(at) = same_file(reference, uri, source) else {
                stable = false;
                continue;
            };
            if at == signature.name {
                declaration = true;
                continue;
            }
            let Some(index) = token_at(&tokens, at).filter(|&index| {
                tokens[index].text == tokens[callee].text
                    && index.checked_sub(1).is_none_or(|previous| {
                        !matches!(tokens[previous].text, "function" | "." | ":")
                    })
            }) else {
                stable = false;
                continue;
            };
            let Some((arguments, consumed)) = arguments(text, &tokens[index + 1..]) else {
                stable = false;
                continue;
            };
            for (slot, flow) in &mut parameters {
                let direct = arguments.get(*slot).is_some_and(|argument| {
                    flow.add_literal(text, argument, names) == Some(argument.len())
                });
                flow.stable &= direct;
            }
            if let Some(flow) = &mut result {
                let end = index + 1 + consumed;
                let call = at..tokens[end - 1].span.end;
                flow.result_calls.push(call.clone());
                if !call_ends(&tokens, end) {
                    flow.stable = false;
                } else if let Some(local) = locals
                    .get(&index)
                    .filter(|local| proven_local(text, &tokens[local.keyword]))
                {
                    if let Some(annotation) = local.annotation {
                        flow.annotated_bindings.push((local.binding, annotation));
                    } else {
                        flow.bindings.push(local.binding);
                    }
                } else {
                    discarded.push(call);
                }
            }
        }
        let stable = stable && declaration;
        flows.extend(parameters.into_iter().map(|(_, mut flow)| {
            flow.stable &= stable;
            flow
        }));
        if let Some(mut flow) = result {
            flow.stable = flow.stable && stable && discarded_calls(text, &mut discarded);
            flows.push(flow);
        }
    }
    Ok(flows)
}

struct InitializedLocal {
    keyword: usize,
    binding: usize,
    annotation: Option<usize>,
}

fn initialized_locals(tokens: &[Token<'_>]) -> BTreeMap<usize, InitializedLocal> {
    tokens
        .iter()
        .enumerate()
        .filter_map(|(keyword, token)| {
            if !matches!(token.text, "local" | "const") {
                return None;
            }
            let [binding, rest @ ..] = &tokens[keyword + 1..] else {
                return None;
            };
            if !Language::valid_luau_rename_name(binding.text) {
                return None;
            }
            let (annotation, consumed) = if rest.first()?.text == ":" {
                let (annotation, consumed) = annotated_type(rest)?;
                (Some(annotation), consumed)
            } else {
                (None, 0)
            };
            if rest.get(consumed)?.text != "=" {
                return None;
            }
            Some((
                keyword + 3 + consumed,
                InitializedLocal {
                    keyword,
                    binding: binding.span.start,
                    annotation,
                },
            ))
        })
        .collect()
}

fn call_ends(tokens: &[Token<'_>], end: usize) -> bool {
    tokens.get(end).is_none_or(|token| {
        !matches!(
            token.text,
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
        ) && !token.text.starts_with(['\'', '"', '`', '['])
    })
}

fn discarded_calls(text: &str, calls: &mut [Range<usize>]) -> bool {
    if calls.is_empty() {
        return true;
    }
    // A standalone block can only replace a complete statement.
    calls.sort_unstable_by_key(|call| call.start);
    let mut draft = String::new();
    let mut at = 0;
    for call in calls {
        if call.start < at {
            return false;
        }
        draft.push_str(&text[at..call.start]);
        draft.push_str(" do end ");
        at = call.end;
    }
    draft.push_str(&text[at..]);
    zeph_luau::authoring::check_syntax(&draft).is_ok()
}
