use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

use super::protocol::Position;
use super::{Job, Language, OpenDocuments, Overlay, Server, Source, Work};

#[cfg(feature = "luau")]
mod luau;

#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(in crate::editor::script_editor) struct RenameFileEdits {
    pub(in crate::editor::script_editor) uri: Url,
    pub(in crate::editor::script_editor) edits: Vec<RenameTextEdit>,
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::editor::script_editor) struct RenameTextEdit {
    pub(in crate::editor::script_editor) range: RenameRange,
    pub(in crate::editor::script_editor) new_text: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(in crate::editor::script_editor) struct RenameRange {
    pub(in crate::editor::script_editor) start: RenamePosition,
    pub(in crate::editor::script_editor) end: RenamePosition,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(in crate::editor::script_editor) struct RenamePosition {
    pub(in crate::editor::script_editor) line: u32,
    pub(in crate::editor::script_editor) character: u32,
}

impl From<RenamePosition> for Position {
    fn from(position: RenamePosition) -> Self {
        Self {
            line: position.line as usize,
            character: position.character as usize,
        }
    }
}

#[derive(Default)]
pub(super) struct Rename {
    next_request: u64,
    state: Option<State>,
}

enum State {
    Queued {
        request: u64,
        cursor: usize,
        new_name: String,
        overlays: Vec<Overlay>,
    },
    Sent(u64),
    Ready(Result<Vec<RenameFileEdits>>),
}

impl Rename {
    pub(super) fn receive(&mut self, request: u64, result: Result<Vec<RenameFileEdits>>) {
        if matches!(self.state, Some(State::Sent(sent)) if sent == request) {
            self.state = Some(State::Ready(result));
        }
    }

    pub(super) fn worker_stopped(&mut self) {
        if matches!(self.state, Some(State::Queued { .. } | State::Sent(_))) {
            self.state = Some(State::Ready(Err(anyhow::anyhow!(
                "Script language server stopped during rename"
            ))));
        }
    }
}

impl Language {
    pub(in crate::editor::script_editor) fn can_rename(&self, text: &str) -> bool {
        self.worker.is_some() && self.rename_supported && text.len() <= MAX_SCRIPT_SOURCE_BYTES
    }

    pub(in crate::editor::script_editor) fn rename_at(
        &mut self,
        cursor: usize,
        new_name: String,
        files: impl Iterator<Item = (PathBuf, String)>,
        ctx: &egui::Context,
    ) {
        self.close_completions();
        self.definition.clear();
        self.hover.clear();
        self.rename.next_request = self.rename.next_request.wrapping_add(1);
        self.rename.state = Some(match rename_overlays(files) {
            Ok(overlays) => State::Queued {
                request: self.rename.next_request,
                cursor,
                new_name,
                overlays,
            },
            Err(error) => State::Ready(Err(error)),
        });
        ctx.request_repaint();
    }

    pub(in crate::editor::script_editor) fn rename_pending(&self) -> bool {
        matches!(
            self.rename.state,
            Some(State::Queued { .. } | State::Sent(_))
        )
    }

    pub(in crate::editor::script_editor) fn take_rename(
        &mut self,
    ) -> Option<Result<Vec<RenameFileEdits>>> {
        match self
            .rename
            .state
            .take_if(|state| matches!(state, State::Ready(_)))
        {
            Some(State::Ready(result)) => Some(result),
            _ => None,
        }
    }

    pub(in crate::editor::script_editor) fn cancel_rename(&mut self) {
        self.rename.state = None;
    }

    pub(super) fn update_rename(&mut self, path: &Path, text: &str, ctx: &egui::Context) {
        let Some(State::Queued {
            request,
            cursor,
            new_name,
            overlays,
        }) = &self.rename.state
        else {
            return;
        };
        let Ok(uri) = Url::from_file_path(path) else {
            self.rename.state = Some(State::Ready(Err(anyhow::anyhow!(
                "Cannot address the script source file"
            ))));
            return;
        };
        let request = *request;
        let job = Job {
            uri,
            text: text.to_owned(),
            revision: self.revision,
            cursor: Some(*cursor),
            overlays: overlays.clone(),
        };
        let new_name = new_name.clone();
        if self.submit(
            Work::Rename {
                request,
                job,
                new_name,
            },
            ctx,
        ) {
            self.rename.state = Some(State::Sent(request));
            self.token_revision = None;
            self.pending_at = Some(Instant::now());
        }
    }
}

fn rename_overlays(files: impl Iterator<Item = (PathBuf, String)>) -> Result<Vec<Overlay>> {
    let mut seen = HashSet::new();
    files
        .map(|(path, text)| {
            ensure!(
                text.len() <= MAX_SCRIPT_SOURCE_BYTES,
                "Rename source exceeds the size limit"
            );
            let uri = Url::from_file_path(path)
                .map_err(|_| anyhow::anyhow!("Cannot address a rename source file"))?;
            ensure!(
                seen.insert(uri.clone()),
                "Rename source files contain duplicates"
            );
            Ok(Overlay {
                uri,
                text: Arc::from(text),
            })
        })
        .collect()
}

pub(super) fn lookup(
    server: &mut Server,
    open: &mut OpenDocuments,
    job: Job,
    new_name: String,
) -> Result<Vec<RenameFileEdits>> {
    ensure!(
        server.rename_provider,
        "Language server has no rename provider"
    );
    let Job {
        uri,
        text,
        revision,
        cursor,
        overlays,
    } = job;
    let text: Arc<str> = Arc::from(text);
    let cursor = cursor.context("Missing rename source position")?;
    let position = Source::new(&text)
        .position(cursor)
        .context("Invalid rename source position")?;
    open.sync(server, &uri, &text, revision, overlays)?;
    #[cfg(feature = "luau")]
    if server.document_language() == "luau"
        && let Some(edits) =
            luau::exported_alias::lookup(server, open, &uri, &text, cursor, revision, &new_name)?
    {
        return Ok(edits);
    }
    #[cfg(feature = "luau")]
    if server.document_language() == "luau"
        && let Some(edits) =
            luau::imported_record::lookup(server, open, &uri, cursor, revision, &new_name)?
    {
        return Ok(edits);
    }
    let edits = request_edits(server, open, &uri, position, &new_name)?;
    #[cfg(feature = "luau")]
    if server.document_language() == "luau" {
        luau::imported_record::check_provider_edits(open, &uri, cursor, &new_name, &edits)?;
    }
    #[cfg(feature = "luau")]
    let mut edits = edits;
    #[cfg(feature = "luau")]
    if server.document_language() == "luau"
        && server.document_symbol_provider
        && let [file] = edits.as_mut_slice()
        && file.uri == uri
    {
        luau::check(server, open, &text, cursor, revision, &new_name, file)?;
    }
    Ok(edits)
}

fn request_edits(
    server: &mut Server,
    open: &OpenDocuments,
    uri: &Url,
    position: Position,
    new_name: &str,
) -> Result<Vec<RenameFileEdits>> {
    let response = server.request(
        "textDocument/rename",
        json!({"textDocument": {"uri": uri.as_str()}, "position": position, "newName": new_name}),
    )?;
    workspace_edits(response, &open.versions)
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum WorkspaceEdit {
    Changes {
        changes: BTreeMap<String, Vec<RenameTextEdit>>,
    },
    DocumentChanges {
        #[serde(rename = "documentChanges")]
        document_changes: Vec<WireFileEdits>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireFileEdits {
    text_document: WireDocument,
    edits: Vec<RenameTextEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireDocument {
    uri: String,
    version: Value,
}

fn workspace_edits(response: Value, versions: &HashMap<Url, u64>) -> Result<Vec<RenameFileEdits>> {
    if response.is_null() || response.as_object().is_some_and(serde_json::Map::is_empty) {
        return Ok(Vec::new());
    }
    let (mut files, mut seen) = (Vec::new(), HashSet::new());
    let mut add =
        |uri: String, version: Option<Value>, mut edits: Vec<RenameTextEdit>| -> Result<()> {
            let uri = Url::parse(&uri).context("Invalid rename file URI")?;
            ensure!(
                uri.scheme() == "file" && uri.query().is_none() && uri.fragment().is_none(),
                "Rename only supports local file edits"
            );
            let path = uri
                .to_file_path()
                .map_err(|_| anyhow::anyhow!("Cannot address the rename file"))?;
            // The servers can lowercase Windows drives or percent-encode the colon.
            let uri = Url::from_file_path(path)
                .map_err(|_| anyhow::anyhow!("Cannot address the rename file"))?;
            ensure!(
                seen.insert(uri.clone()),
                "Rename returned duplicate file edits"
            );
            if let Some(version) = version {
                ensure!(
                    match versions.get(&uri) {
                        Some(&current) => version.as_u64() == Some(current),
                        None => version.is_null(),
                    },
                    "Rename returned edits for a stale source version"
                );
            }
            ensure!(
            edits
                .iter()
                .all(|edit| edit.range.start <= edit.range.end && !edit.new_text.contains('\0')),
            "Rename returned an invalid text edit"
        );
            // Luau can report the same reference more than once.
            edits.sort_unstable_by(|a, b| {
                a.range
                    .cmp(&b.range)
                    .then_with(|| a.new_text.cmp(&b.new_text))
            });
            edits.dedup();
            if !edits.is_empty() {
                files.push(RenameFileEdits { uri, edits });
            }
            Ok(())
        };
    match serde_json::from_value(response).context("Rename returned unsupported workspace edits")? {
        WorkspaceEdit::Changes { changes } => {
            for (uri, edits) in changes {
                add(uri, None, edits)?;
            }
        }
        WorkspaceEdit::DocumentChanges { document_changes } => {
            for WireFileEdits {
                text_document,
                edits,
            } in document_changes
            {
                add(text_document.uri, Some(text_document.version), edits)?;
            }
        }
    }
    files.sort_unstable_by(|a, b| a.uri.as_str().cmp(b.uri.as_str()));
    Ok(files)
}
