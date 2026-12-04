use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use url::Url;

use super::{
    Draft, Language, OpenDocuments, RenameFileEdits, RenameTextEdit, Server, Source, edit_range,
    exported_alias::{generic_uses, locations, same_file, type_uses},
    type_diagnostics, typed_records,
};

mod aliases;
mod receivers;
#[cfg(test)]
mod tests;

type Edits = BTreeMap<Url, Vec<RenameTextEdit>>;
type Sources = Vec<(Url, Arc<str>)>;

#[derive(Clone, Copy)]
struct Names<'a> {
    old: &'a str,
    new: &'a str,
}

struct Export {
    file: usize,
    anchor: usize,
    body: usize,
    name: Range<usize>,
    key: Range<usize>,
    conflict: bool,
}

struct Connection {
    file: usize,
    uses: Vec<usize>,
}

pub(in super::super) fn lookup(
    server: &mut Server,
    open: &mut OpenDocuments,
    uri: &Url,
    cursor: usize,
    revision: u64,
    new: &str,
) -> Result<Option<Vec<RenameFileEdits>>> {
    if !server.definition_provider || !server.legend.iter().any(|kind| kind == "type") {
        return Ok(None);
    }
    let mut sources: Sources = open
        .sources
        .iter()
        .map(|(uri, text)| (uri.clone(), Arc::clone(text)))
        .collect();
    if sources.len() < 2 {
        return Ok(None);
    }
    sources.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let origin = sources
        .binary_search_by(|(file, _)| file.cmp(uri))
        .ok()
        .context("Missing Luau rename source")?;
    let text = &sources[origin].1;
    let tokens = typed_records::tokens(text);
    let Some(selection) = receivers::field_selection(&tokens, cursor) else {
        return Ok(None);
    };
    let old = &text[selection.clone()];
    if !Language::valid_luau_rename_name(old) {
        return Ok(None);
    }
    let names = Names { old, new };
    let exports = exports(&sources, names);
    if exports.is_empty() {
        return Ok(None);
    }
    let target = if let Some(target) = exports
        .iter()
        .find(|target| target.file == origin && target.key == selection)
    {
        Some(target)
    } else {
        let selection =
            receivers::selected_type(server, uri, text, &tokens, selection.clone(), names)?;
        target_type(server, &sources, &exports, origin, &tokens, selection)?
    };
    let Some(target) = target else {
        return Ok(None);
    };
    let connected = aliases::connections(server, &sources, target)?;
    if origin == target.file
        && !connected.forwarded
        && connected
            .files
            .iter()
            .all(|connection| connection.file == target.file)
    {
        return Ok(None);
    }
    let edits = collect(server, &sources, target, &connected.files, names)?;
    let origin_range = edit_range(&Source::new(text), &selection)?;
    ensure!(
        edits
            .get(uri)
            .is_some_and(|edits| edits.iter().any(|edit| edit.range == origin_range)),
        "The selected field could not be linked to the exported Luau record."
    );
    verify(server, open, &sources, target, &edits, names, revision)?;
    Ok(Some(
        edits
            .into_iter()
            .map(|(uri, edits)| RenameFileEdits { uri, edits })
            .collect(),
    ))
}

fn exports(sources: &Sources, names: Names<'_>) -> Vec<Export> {
    let mut exports = Vec::new();
    for (file, (_, text)) in sources.iter().enumerate() {
        if !text.contains("export") || !text.contains(names.old) {
            continue;
        }
        let tokens = typed_records::tokens(text);
        for record in typed_records::scan(text, names.old, names.new).aliases {
            let [key] = record.old.as_slice() else {
                continue;
            };
            let Ok(index) = tokens.binary_search_by_key(&record.anchor, |token| token.span.start)
            else {
                continue;
            };
            if let [export, kind, name, ..] = &tokens[index..]
                && export.text == "export"
                && kind.text == "type"
            {
                exports.push(Export {
                    file,
                    anchor: record.anchor,
                    body: record.body,
                    name: name.span.clone(),
                    key: key.clone(),
                    conflict: record.conflicts,
                });
            }
        }
    }
    exports
}

fn target_type<'a>(
    server: &mut Server,
    sources: &Sources,
    exports: &'a [Export],
    origin: usize,
    tokens: &[typed_records::Token<'_>],
    selected: receivers::SelectedType,
) -> Result<Option<&'a Export>> {
    let (uri, text) = &sources[origin];
    let source = Source::new(text);
    let annotation = match selected {
        receivers::SelectedType::Annotation(annotation) => annotation,
        receivers::SelectedType::Receiver(at) => {
            let definitions = super::definition::request_type_locations(
                server,
                uri,
                source
                    .position(at)
                    .context("Invalid Luau receiver position")?,
            )?;
            let [definition] = definitions.as_slice() else {
                return Ok(None);
            };
            if let Some(target) = exports.iter().find(|target| {
                let (uri, text) = &sources[target.file];
                same_file(definition, uri)
                    && definition.start_byte(&Source::new(text)) == Some(target.body)
            }) {
                return Ok(Some(target));
            }
            let Some(at) = definition
                .start_byte(&source)
                .filter(|_| same_file(definition, uri))
            else {
                return Ok(None);
            };
            let Ok(index) = tokens.binary_search_by_key(&at, |token| token.span.start) else {
                return Ok(None);
            };
            let Some((annotation, _)) = typed_records::named_type(&tokens[index..]) else {
                return Ok(None);
            };
            annotation
        }
        receivers::SelectedType::Unknown => return Ok(None),
    };
    follow_aliases(server, sources, exports, origin, annotation)
}

fn follow_aliases<'a>(
    server: &mut Server,
    sources: &Sources,
    exports: &'a [Export],
    file: usize,
    at: usize,
) -> Result<Option<&'a Export>> {
    let mut pending = vec![(file, at, false)];
    let mut visited = BTreeSet::new();
    while let Some((file, at, structural)) = pending.pop() {
        if !visited.insert((file, at, structural)) {
            continue;
        }
        let (uri, text) = &sources[file];
        let source = Source::new(text);
        let tokens = typed_records::tokens(text);
        let Some(annotation) = tokens.iter().find(|token| token.span.start == at) else {
            continue;
        };
        let qualified = receivers::qualifier(&tokens, at).is_some();
        if !qualified && text.contains('<') {
            let uses = type_uses(server, uri, text, annotation.text)?;
            if generic_uses(server, uri, text, annotation.text, &uses)?.contains(&at) {
                continue;
            }
        }
        let definitions = locations(server, uri, &source, at)?;
        if let Some(target) = identify(sources, exports, &definitions)? {
            ensure!(
                !structural,
                "This exported record is used in an unsupported Luau type expression in {}.",
                uri.path()
            );
            return Ok(Some(target));
        }
        if qualified
            && exports.iter().any(|target| {
                &sources[target.file].1[target.name.clone()] == annotation.text
                    && definitions
                        .iter()
                        .any(|location| same_module(location, &sources[target.file].0))
            })
        {
            anyhow::bail!(
                "Luau could not match this record to the current source. Check the import path and try again."
            );
        }
        let [definition] = definitions.as_slice() else {
            continue;
        };
        let Some(next) = sources
            .iter()
            .position(|(uri, _)| same_file(definition, uri))
        else {
            ensure!(
                !sources.iter().any(|(uri, _)| same_module(definition, uri)),
                "Luau could not match this record to the current source. Check the import path and try again."
            );
            continue;
        };
        let source = &sources[next].1;
        let Some(start) = definition.start_byte(&Source::new(source)) else {
            continue;
        };
        match aliases::alias_types(source, start, annotation.text) {
            Some(aliases::AliasTypes::Direct(rhs)) => pending.push((next, rhs, structural)),
            Some(aliases::AliasTypes::Structural(names)) => {
                pending.extend(names.into_iter().map(|rhs| (next, rhs, true)))
            }
            None => (),
        }
    }
    Ok(None)
}

pub(in super::super) fn check_provider_edits(
    open: &OpenDocuments,
    origin: &Url,
    cursor: usize,
    new: &str,
    edits: &[RenameFileEdits],
) -> Result<()> {
    if edits.iter().all(|file| file.uri == *origin) {
        return Ok(());
    }
    let origin_text = &open.sources[origin];
    let tokens = typed_records::tokens(origin_text);
    let Some(selection) = receivers::field_selection(&tokens, cursor) else {
        return Ok(());
    };
    let old = &origin_text[selection];
    if !Language::valid_luau_rename_name(old) {
        return Ok(());
    }
    let mut sources = Sources::new();
    for file in edits {
        if let Some(text) = open.sources.get(&file.uri) {
            sources.push((file.uri.clone(), Arc::clone(text)));
        }
    }
    let roots = exports(&sources, Names { old, new });
    ensure!(
        !roots.iter().any(|root| {
            let (uri, text) = &sources[root.file];
            edits
                .iter()
                .filter(|file| file.uri == *uri)
                .flat_map(|file| &file.edits)
                .any(|edit| {
                    super::bytes(&Source::new(text), edit.range)
                        .is_some_and(|span| span == root.key)
                })
        }),
        "This imported field has uses that Luau could not safely resolve."
    );
    Ok(())
}

fn identify<'a>(
    sources: &Sources,
    exports: &'a [Export],
    definitions: &[super::definition::Location],
) -> Result<Option<&'a Export>> {
    let candidate = exports.iter().find(|target| {
        definitions
            .iter()
            .any(|definition| points_at(sources, target, definition))
    });
    ensure!(
        candidate.is_none() || definitions.len() == 1,
        "This Luau type has multiple definitions."
    );
    Ok(candidate)
}

fn points_at(sources: &Sources, target: &Export, location: &super::definition::Location) -> bool {
    let (uri, text) = &sources[target.file];
    same_file(location, uri)
        && location
            .start_byte(&Source::new(text))
            .is_some_and(|start| start == target.anchor || start == target.name.start)
}

fn same_module(location: &super::definition::Location, uri: &Url) -> bool {
    same_file(location, uri)
        || cfg!(windows)
            && location
                .uri()
                .to_file_path()
                .ok()
                .zip(uri.to_file_path().ok())
                .is_some_and(|(location, uri)| {
                    location.as_os_str().eq_ignore_ascii_case(uri.as_os_str())
                })
}

fn collect(
    server: &mut Server,
    sources: &Sources,
    target: &Export,
    connected: &[Connection],
    names: Names<'_>,
) -> Result<Edits> {
    ensure!(
        !target.conflict,
        "This exported record already has a field named {}.",
        names.new
    );
    let mut edits = BTreeMap::new();
    for connection in connected {
        let (uri, text) = &sources[connection.file];
        zeph_luau::authoring::check_syntax(text).with_context(|| {
            format!(
                "Fix Luau syntax in {} before renaming this field",
                uri.path()
            )
        })?;
        let mut spans = receivers::collect(server, uri, text, &connection.uses, names)?;
        if connection.file == target.file {
            spans.push(target.key.clone());
        }
        if !spans.is_empty() {
            spans.sort_unstable_by_key(|span| span.start);
            spans.dedup();
            let source = Source::new(text);
            edits.insert(
                uri.clone(),
                spans
                    .iter()
                    .map(|span| {
                        Ok(RenameTextEdit {
                            range: edit_range(&source, span)?,
                            new_text: names.new.into(),
                        })
                    })
                    .collect::<Result<_>>()?,
            );
        }
    }
    Ok(edits)
}

fn verify(
    server: &mut Server,
    open: &mut OpenDocuments,
    sources: &Sources,
    target: &Export,
    edits: &Edits,
    names: Names<'_>,
    revision: u64,
) -> Result<()> {
    let mut proposed = sources.clone();
    let mut drafts = Vec::new();
    let mut diagnostics = Vec::new();
    let mut inverse_root = None;
    for (file, (uri, text)) in sources.iter().enumerate() {
        let source = Source::new(text);
        if server.diagnostic_provider {
            diagnostics.push(type_diagnostics::read(server, uri, &source)?);
        }
        let Some(edits) = edits.get(uri) else {
            continue;
        };
        let cursor = if file == target.file {
            target.key.start
        } else {
            super::bytes(&source, edits[0].range)
                .context("Invalid imported field edit")?
                .start
        };
        let draft = Draft::prepare(text, &source, cursor, names.new, edits)?;
        zeph_luau::authoring::check_syntax(&draft.text)
            .context("The proposed name makes the Luau source invalid")?;
        if file == target.file {
            inverse_root = Some(draft.cursor);
        }
        proposed[file].1 = Arc::clone(&draft.text);
        drafts.push((file, draft));
    }
    let inverse_root = inverse_root.context("Missing edited Luau declaration")?;
    let active = open.active.take();
    let verified = (|| {
        for &(file, _) in &drafts {
            let (uri, text) = &proposed[file];
            open.change(server, uri, text, revision)?;
        }
        let reversed = Names {
            old: names.new,
            new: names.old,
        };
        let reversed_exports = exports(&proposed, reversed);
        let reversed_target = reversed_exports
            .iter()
            .find(|candidate| candidate.file == target.file && candidate.key.start == inverse_root)
            .context("The renamed Luau field could not be located")?;
        let connected = aliases::connections(server, &proposed, reversed_target)?;
        let reversed_edits = collect(
            server,
            &proposed,
            reversed_target,
            &connected.files,
            reversed,
        )?;
        ensure!(
            reversed_edits.len() == drafts.len()
                && drafts.iter().all(|(file, draft)| {
                    let (uri, text) = &proposed[*file];
                    reversed_edits
                        .get(uri)
                        .is_some_and(|edits| draft.matches(&Source::new(text), edits))
                }),
            "The proposed name changes which Luau references belong to this field."
        );
        for (file, original) in diagnostics.iter().enumerate() {
            let (uri, text) = &proposed[file];
            let (old_ranges, new_ranges) = drafts
                .iter()
                .find(|(index, _)| *index == file)
                .map_or((&[][..], &[][..]), |(_, draft)| {
                    (&draft.original_ranges[..], &draft.ranges[..])
                });
            type_diagnostics::verify(
                original,
                type_diagnostics::read(server, uri, &Source::new(text))?,
                old_ranges,
                new_ranges,
                names.old,
                names.new,
            )?;
        }
        Ok(())
    })();
    let mut restored = Ok(());
    for (file, _) in drafts {
        let (uri, text) = &sources[file];
        restored = restored.and(open.change(server, uri, text, revision));
    }
    open.active = active;
    restored.context("Could not restore the Luau sources after checking the field rename")?;
    verified
}
