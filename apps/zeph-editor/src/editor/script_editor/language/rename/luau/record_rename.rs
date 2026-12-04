use std::ops::Range;

use anyhow::{Context, Result, ensure};
use url::Url;

use super::{
    Language, OpenDocuments, RenameFileEdits, RenameTextEdit, Server, Source, Symbol, bindings,
    bytes, definition_starts, edit_range, request_edits, typed_records,
};
use typed_records::Record;

pub(super) mod contextual;

pub(super) fn extend(
    server: &mut Server,
    open: &OpenDocuments,
    source: &Source<'_>,
    cursor: usize,
    new_name: &str,
    symbols: &[Symbol],
    file: &mut RenameFileEdits,
) -> Result<bool> {
    let text = source.text();
    let spans: Vec<_> = file
        .edits
        .iter()
        .filter_map(|edit| bytes(source, edit.range))
        .collect();
    let Some(name) = spans.iter().find(|span| span.contains(&cursor)) else {
        return Ok(false);
    };
    let old_name = &text[name.clone()];
    if !Language::valid_luau_rename_name(old_name) {
        return Ok(false);
    }
    let records = typed_records::scan(text, old_name, new_name);
    let present = |span: &Range<usize>| {
        spans
            .binary_search_by_key(&span.start, |old| old.start)
            .is_ok_and(|index| spans[index] == *span)
    };
    let selected = |record: &Record| record.old.iter().any(&present);
    let mut matched: Vec<_> = records
        .aliases
        .iter()
        .filter(|alias| selected(alias))
        .map(|alias| alias.anchor)
        .collect();
    if records.aliases.is_empty() {
        return Ok(false);
    }
    let contextual = contextual::linked(
        server,
        &file.uri,
        source,
        symbols,
        (old_name, new_name),
        |server, at| aliased_record(server, &file.uri, source, at, &records.aliases),
    )?;
    matched.extend(
        contextual
            .iter()
            .filter(|link| selected(&link.constructor))
            .map(|link| link.alias),
    );
    if matched.is_empty()
        && server.definition_provider
        && let Some((_, at)) =
            bindings::member_uses(text, old_name).find(|&(start, _)| start == name.start)
    {
        let definitions = definition_starts(server, &file.uri, source, at)?;
        matched.extend(
            records
                .aliases
                .iter()
                .filter(|alias| alias.old.iter().any(|key| definitions.contains(&key.start)))
                .map(|alias| alias.anchor),
        );
    }
    if matched.is_empty()
        && !records.constructors.iter().any(&selected)
        && !records.literals.iter().any(&selected)
    {
        return Ok(false);
    }
    let annotations = records
        .constructors
        .iter()
        .map(|constructor| {
            if server.definition_provider {
                aliased_record(
                    server,
                    &file.uri,
                    source,
                    constructor.anchor,
                    &records.aliases,
                )
            } else {
                Ok(None)
            }
        })
        .collect::<Result<Vec<_>>>()?;
    matched.extend(
        records
            .constructors
            .iter()
            .zip(&annotations)
            .filter_map(|(constructor, &alias)| selected(constructor).then_some(alias).flatten()),
    );
    let mut indirect = Vec::new();
    if server.definition_provider && !records.literals.is_empty() {
        for use_site in &records.indirect {
            let Some(alias) = aliased_record(
                server,
                &file.uri,
                source,
                use_site.annotation,
                &records.aliases,
            )?
            else {
                continue;
            };
            let origin = definition_starts(server, &file.uri, source, use_site.value)?;
            let [anchor] = origin.as_slice() else {
                continue;
            };
            let Some(literal) = records
                .literals
                .iter()
                .find(|literal| literal.anchor == *anchor)
            else {
                continue;
            };
            if selected(literal) {
                matched.push(alias);
            }
            indirect.push((literal, alias));
        }
    }
    matched.sort_unstable();
    matched.dedup();
    if matched.is_empty() {
        return Ok(false);
    }
    ensure!(
        matched.len() == 1,
        "This rename touches more than one typed record."
    );
    let root = matched[0];
    let alias = records
        .aliases
        .iter()
        .find(|alias| alias.anchor == root)
        .context("Missing typed record declaration")?;
    ensure!(
        !alias.conflicts,
        "This record already has a field named {new_name}."
    );
    let [key] = alias.old.as_slice() else {
        anyhow::bail!("This typed record does not have one declaration for {old_name}.");
    };

    if !present(key) {
        let position = source
            .position(key.start)
            .context("Invalid record field position")?;
        let mut related = request_edits(server, open, &file.uri, position, new_name)?;
        let [related] = related.as_mut_slice() else {
            anyhow::bail!("The Luau server did not locate the typed field in this script.");
        };
        ensure!(
            related.uri == file.uri
                && related
                    .edits
                    .iter()
                    .any(|edit| bytes(source, edit.range).as_ref() == Some(key)),
            "The Luau server did not include the typed field declaration."
        );
        file.edits.append(&mut related.edits);
    }

    let mut linked: Vec<_> = records
        .constructors
        .iter()
        .zip(annotations)
        .filter_map(|(constructor, target)| (target == Some(root)).then_some(constructor))
        .collect();
    for link in contextual.iter().filter(|link| link.alias == root) {
        ensure!(
            link.stable,
            "This function can be used through another binding or reassigned. The constructor's record is uncertain."
        );
        linked.push(&link.constructor);
    }
    for (literal, alias) in &indirect {
        if *alias != root {
            continue;
        }
        ensure!(
            !indirect
                .iter()
                .any(|(other, target)| other.anchor == literal.anchor && *target != root),
            "This table supplies more than one typed record."
        );
        linked.push(*literal);
    }
    linked.sort_unstable_by_key(|record| record.anchor);
    linked.dedup_by_key(|record| record.anchor);
    let mut declarations = vec![key.start];
    for constructor in linked {
        ensure!(
            !constructor.conflicts,
            "A constructor for this record already has a field named {new_name}."
        );
        for span in &constructor.old {
            declarations.push(span.start);
            if let Some(before) = span.start.checked_sub(1)
                && matches!(text.as_bytes().get(before), Some(b'\'' | b'"'))
            {
                declarations.push(before);
            }
            if !present(span) {
                file.edits.push(RenameTextEdit {
                    range: edit_range(source, span)?,
                    new_text: new_name.into(),
                });
            }
        }
    }
    if server.definition_provider {
        for (start, at) in bindings::member_uses(text, old_name) {
            let span = start..start + old_name.len();
            if !present(&span)
                && matches!(definition_starts(server, &file.uri, source, at)?.as_slice(),
                    [target] if declarations.contains(target))
            {
                file.edits.push(RenameTextEdit {
                    range: edit_range(source, &span)?,
                    new_text: new_name.into(),
                });
            }
        }
    }
    file.edits.sort_unstable_by_key(|edit| edit.range);
    file.edits.dedup();
    Ok(true)
}

fn aliased_record(
    server: &mut Server,
    uri: &Url,
    source: &Source<'_>,
    annotation: usize,
    aliases: &[Record],
) -> Result<Option<usize>> {
    let candidates = definition_starts(server, uri, source, annotation)?;
    Ok(match candidates.as_slice() {
        [start]
            if aliases
                .iter()
                .any(|alias| alias.anchor == *start && !alias.old.is_empty()) =>
        {
            Some(*start)
        }
        _ => None,
    })
}
