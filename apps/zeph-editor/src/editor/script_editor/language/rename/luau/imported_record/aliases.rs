use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::ops::Range;

use anyhow::{Result, ensure};

use super::super::{
    Language, Server, Source,
    definition::Location,
    exported_alias::{generic_uses, locations, same_file, type_uses},
    typed_records::{Token, after_angles, export_start, named_type, tokens},
};
use super::{Connection, Export, Sources, receivers, same_module};

pub(super) struct Connections {
    pub(super) files: Vec<Connection>,
    pub(super) forwarded: bool,
}

struct Declaration {
    anchor: usize,
    keyword: usize,
    name: Range<usize>,
    exported: bool,
}

impl Declaration {
    fn starts_at(&self, at: usize) -> bool {
        at == self.anchor || at == self.keyword || at == self.name.start
    }
}

struct NamedAlias {
    declaration: Declaration,
    rhs: usize,
}

pub(super) enum AliasTypes {
    Direct(usize),
    Structural(Vec<usize>),
}

struct File<'a> {
    source: Source<'a>,
    tokens: Vec<Token<'a>>,
    forwarders: Vec<(Declaration, usize)>,
}

struct Usage {
    file: usize,
    at: usize,
    definitions: Vec<Location>,
}

pub(super) fn connections(
    server: &mut Server,
    sources: &Sources,
    target: &Export,
) -> Result<Connections> {
    let files: Vec<_> = sources
        .iter()
        .map(|(_, text)| {
            let tokens = tokens(text);
            let forwarders = named_aliases(text, &tokens)
                .filter_map(|alias| Some((alias.declaration, direct_type(&tokens[alias.rhs..])?)))
                .collect();
            File {
                source: Source::new(text),
                tokens,
                forwarders,
            }
        })
        .collect();
    let root = Declaration {
        anchor: target.anchor,
        keyword: target.anchor,
        name: target.name.clone(),
        exported: true,
    };
    let mut pending = vec![(target.file, &root)];
    let mut visited = BTreeSet::new();
    let mut uses_by_name = BTreeMap::new();
    let mut linked = BTreeMap::from([(target.file, Vec::new())]);
    while let Some((file, declaration)) = pending.pop() {
        if !visited.insert((file, declaration.name.start)) {
            continue;
        }
        let (owner, text) = &sources[file];
        let name = &text[declaration.name.clone()];
        let uses = match uses_by_name.entry(name) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(resolve_uses(server, sources, &files, name)?),
        };
        for usage in uses {
            if usage.file == file && usage.at == declaration.name.start {
                continue;
            }
            let (uri, _) = &sources[usage.file];
            let consumer = &files[usage.file];
            let qualifier = receivers::qualifier(&consumer.tokens, usage.at);
            let matched = usage.definitions.iter().any(|definition| {
                same_file(definition, owner)
                    && definition
                        .start_byte(&files[file].source)
                        .is_some_and(|at| declaration.starts_at(at))
            });
            if matched {
                ensure!(
                    usage.definitions.len() == 1,
                    "This Luau type has multiple definitions."
                );
                if let Some(qualifier) = qualifier {
                    receivers::check_qualifier(
                        server,
                        uri,
                        &consumer.source,
                        &consumer.tokens,
                        qualifier,
                    )?;
                }
                if let Some((alias, _)) =
                    consumer.forwarders.iter().find(|(_, rhs)| *rhs == usage.at)
                {
                    pending.push((usage.file, alias));
                    linked.entry(usage.file).or_default();
                } else {
                    linked.entry(usage.file).or_default().push(usage.at);
                }
            } else if declaration.exported
                && let Some(qualifier) = qualifier
            {
                let related_definition =
                    usage.definitions.iter().any(|loc| same_module(loc, owner));
                let related_qualifier = usage.definitions.is_empty()
                    && locations(server, uri, &consumer.source, qualifier.span.start)?
                        .iter()
                        .any(|loc| same_module(loc, owner));
                ensure!(
                    !related_definition && !related_qualifier,
                    "Luau could not match this reference to {name} in {} with the current source. Check the import path and try again.",
                    uri.path()
                );
            }
        }
    }
    Ok(Connections {
        forwarded: visited.len() > 1,
        files: linked
            .into_iter()
            .map(|(file, mut uses)| {
                uses.sort_unstable();
                uses.dedup();
                Connection { file, uses }
            })
            .collect(),
    })
}

fn resolve_uses(
    server: &mut Server,
    sources: &Sources,
    files: &[File<'_>],
    name: &str,
) -> Result<Vec<Usage>> {
    let mut resolved = Vec::new();
    for (file, (uri, text)) in sources.iter().enumerate() {
        if !text.contains(name) {
            continue;
        }
        let uses = type_uses(server, uri, text, name)?;
        let generic = generic_uses(server, uri, text, name, &uses)?;
        for span in uses {
            if !generic.contains(&span.start) {
                resolved.push(Usage {
                    file,
                    at: span.start,
                    definitions: locations(server, uri, &files[file].source, span.start)?,
                });
            }
        }
    }
    Ok(resolved)
}

pub(super) fn alias_types(text: &str, declaration: usize, name: &str) -> Option<AliasTypes> {
    let tokens = tokens(text);
    let alias = named_aliases(text, &tokens).find(|alias| {
        alias.declaration.starts_at(declaration) && &text[alias.declaration.name.clone()] == name
    })?;
    let rhs = &tokens[alias.rhs..];
    Some(match direct_type(rhs) {
        Some(at) => AliasTypes::Direct(at),
        None => AliasTypes::Structural(structural_types(rhs)),
    })
}

fn named_aliases<'a>(
    text: &'a str,
    tokens: &'a [Token<'a>],
) -> impl Iterator<Item = NamedAlias> + 'a {
    tokens.iter().enumerate().filter_map(|(index, token)| {
        if token.text != "type" {
            return None;
        }
        let name = tokens.get(index + 1)?;
        if !Language::valid_luau_rename_name(name.text) {
            return None;
        }
        let mut equals = index + 2;
        if tokens.get(equals)?.text == "<" {
            equals = after_angles(tokens, equals)?;
        }
        if tokens.get(equals)?.text != "=" {
            return None;
        }
        let export = export_start(text, tokens, index);
        Some(NamedAlias {
            declaration: Declaration {
                anchor: export.unwrap_or(token.span.start),
                keyword: token.span.start,
                name: name.span.clone(),
                exported: export.is_some(),
            },
            rhs: equals + 1,
        })
    })
}

fn named_reference(tokens: &[Token<'_>]) -> Option<(usize, usize)> {
    let (at, mut end) = named_type(tokens)?;
    if tokens.get(end).is_some_and(|token| token.text == "<") {
        end = after_angles(tokens, end)?;
    }
    Some((at, end))
}

fn direct_type(tokens: &[Token<'_>]) -> Option<usize> {
    let (at, end) = named_reference(tokens)?;
    tokens
        .get(end)
        .is_none_or(|token| !matches!(token.text, "|" | "&" | "?"))
        .then_some(at)
}

// Trace alternatives to refuse a partial rename from a composite's consumer.
fn structural_types(tokens: &[Token<'_>]) -> Vec<usize> {
    let mut groups = vec![tokens];
    let mut names = Vec::new();
    while let Some(mut tail) = groups.pop() {
        if tail
            .first()
            .is_some_and(|token| matches!(token.text, "|" | "&"))
        {
            tail = &tail[1..];
        }
        while let Some(token) = tail.first() {
            let end = if let Some((at, end)) = named_reference(tail) {
                names.push(at);
                end
            } else if let Some(close) = token.close {
                if token.text == "(" {
                    if tail.get(close + 1).is_some_and(|token| token.text == "->")
                        || tail
                            .get(close + 1..close + 3)
                            .is_some_and(|pair| pair[0].text == "-" && pair[1].text == ">")
                    {
                        break;
                    }
                    groups.push(&tail[1..close]);
                }
                close + 1
            } else if token.text == "typeof" {
                let Some(close) = tail.get(1).and_then(|token| token.close) else {
                    break;
                };
                close + 2
            } else {
                1
            };
            let suffix = &tail[end..];
            let optional = suffix.iter().take_while(|token| token.text == "?").count();
            if !suffix
                .get(optional)
                .is_some_and(|token| matches!(token.text, "|" | "&"))
            {
                break;
            }
            tail = &suffix[optional + 1..];
        }
    }
    names
}
