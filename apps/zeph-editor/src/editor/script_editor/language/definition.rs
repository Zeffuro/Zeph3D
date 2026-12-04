use super::{Job, Language, OpenDocuments, Server, Source, Work, protocol::Span};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use url::Url;
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

const MAX_TARGETS: usize = 32;
const UNAVAILABLE: &str = "Definition lookup unavailable";

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(untagged)]
enum WireLocation {
    Link {
        #[serde(rename = "targetUri")]
        uri: String,
        #[serde(rename = "targetSelectionRange")]
        range: Span,
    },
    Source {
        uri: String,
        range: Span,
    },
}

pub(in crate::editor::script_editor) struct Location {
    uri: Url,
    range: Span,
}

impl Location {
    fn parse(value: Value) -> Option<Self> {
        let (WireLocation::Link { uri, range } | WireLocation::Source { uri, range }) =
            serde_json::from_value(value).ok()?;
        let uri = Url::parse(&uri).ok()?;
        (uri.scheme() == "file" && uri.query().is_none() && uri.fragment().is_none())
            .then_some(Self { uri, range })
    }

    pub(in crate::editor::script_editor) fn uri(&self) -> &Url {
        &self.uri
    }

    pub(in crate::editor::script_editor) fn byte(self, text: &str) -> Option<usize> {
        Some(Source::new(text).range(self.range)?.start)
    }

    #[cfg(feature = "luau")]
    pub(super) fn start_byte(&self, source: &Source<'_>) -> Option<usize> {
        source.byte(self.range.start)
    }
}

#[derive(Default)]
pub(super) struct Definition {
    next_request: u64,
    state: Option<State>,
}

enum State {
    Queued { request: u64, cursor: usize },
    Sent(u64),
    Ready(Vec<Location>),
    Message(&'static str),
}

impl Definition {
    pub(super) fn clear(&mut self) {
        self.state = None;
    }

    fn queue(&mut self, cursor: usize) {
        self.next_request = self.next_request.wrapping_add(1);
        self.state = Some(State::Queued {
            request: self.next_request,
            cursor,
        });
    }

    pub(super) fn receive(&mut self, request: u64, result: Result<Vec<Location>>) {
        if matches!(self.state, Some(State::Sent(sent)) if sent == request) {
            self.state = Some(match result {
                Ok(locations) => State::Ready(locations),
                Err(_) => State::Message(UNAVAILABLE),
            });
        }
    }

    pub(super) fn worker_stopped(&mut self) {
        if matches!(self.state, Some(State::Queued { .. } | State::Sent(_))) {
            self.state = Some(State::Message(UNAVAILABLE));
        }
    }

    pub(super) fn status(&self) -> Option<&'static str> {
        match self.state {
            Some(State::Queued { .. } | State::Sent(_)) => Some("Finding definition…"),
            Some(State::Message(message)) => Some(message),
            _ => None,
        }
    }

    pub(super) fn take_locations(&mut self) -> Option<Vec<Location>> {
        if let Some(State::Ready(locations)) =
            self.state.take_if(|state| matches!(state, State::Ready(_)))
        {
            return Some(locations);
        }
        None
    }
}

impl Language {
    pub(super) fn update_definition(&mut self, path: &Path, text: &str, ctx: &egui::Context) {
        let Some(State::Queued { request, cursor }) = self.definition.state else {
            return;
        };
        let Ok(uri) = Url::from_file_path(path) else {
            self.definition.worker_stopped();
            return;
        };
        let job = Job {
            uri,
            text: text.to_owned(),
            revision: self.revision,
            cursor: Some(cursor),
            overlays: self.overlays.clone(),
        };
        if self.submit(Work::Define { request, job }, ctx) {
            self.definition.state = Some(State::Sent(request));
        }
    }

    pub(in crate::editor::script_editor) fn can_define(&self, text: &str) -> bool {
        self.worker.is_some() && text.len() <= MAX_SCRIPT_SOURCE_BYTES
    }

    pub(super) fn define_at(&mut self, cursor: usize, ctx: &egui::Context) {
        self.close_completions();
        self.hover.clear();
        self.definition.queue(cursor);
        ctx.request_repaint();
    }

    pub(in crate::editor::script_editor) fn take_definition(&mut self) -> Option<Vec<Location>> {
        self.definition.take_locations()
    }

    pub(in crate::editor::script_editor) fn definition_not_found(&mut self) {
        self.definition.state = Some(State::Message("No project definition found"));
    }
}

pub(super) fn lookup(
    server: &mut Server,
    open: &mut OpenDocuments,
    job: Job,
) -> Result<Vec<Location>> {
    ensure!(
        server.definition_provider,
        "Language server has no definition provider"
    );
    let Job {
        uri,
        text,
        revision,
        cursor,
        overlays,
    } = job;
    let text: Arc<str> = Arc::from(text);
    let position = cursor
        .and_then(|byte| Source::new(&text).position(byte))
        .context("Invalid definition source position")?;
    open.sync(server, &uri, &text, revision, overlays)?;
    request_locations(server, &uri, position)
}

pub(super) fn request_locations(
    server: &mut Server,
    uri: &Url,
    position: super::protocol::Position,
) -> Result<Vec<Location>> {
    let response = server.request(
        "textDocument/definition",
        json!({"textDocument": {"uri": uri.as_str()}, "position": position}),
    )?;
    Ok(locations(response))
}

#[cfg(feature = "luau")]
pub(super) fn request_type_locations(
    server: &mut Server,
    uri: &Url,
    position: super::protocol::Position,
) -> Result<Vec<Location>> {
    let response = server.request(
        "textDocument/typeDefinition",
        json!({"textDocument": {"uri": uri.as_str()}, "position": position}),
    )?;
    Ok(locations(response))
}

#[cfg(feature = "luau")]
pub(super) fn request_references(
    server: &mut Server,
    uri: &Url,
    position: super::protocol::Position,
) -> Result<Vec<Location>> {
    let response = server.request(
        "textDocument/references",
        json!({"textDocument": {"uri": uri.as_str()}, "position": position,
            "context": {"includeDeclaration": true}}),
    )?;
    match response {
        Value::Array(values) => Ok(values.into_iter().filter_map(Location::parse).collect()),
        Value::Null => Ok(Vec::new()),
        _ => anyhow::bail!("Invalid Luau reference response"),
    }
}

fn locations(response: Value) -> Vec<Location> {
    match response {
        Value::Array(values) => values
            .into_iter()
            .take(MAX_TARGETS)
            .filter_map(Location::parse)
            .collect(),
        value => Location::parse(value).into_iter().collect(),
    }
}
