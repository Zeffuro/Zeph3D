use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Deserialize;

use super::{LOG_TAIL, MAX_BUILD_LOG, SourceSnapshot, TARGET};

#[derive(Clone)]
pub(in crate::editor) struct Diagnostic {
    pub is_warning: bool,
    pub relative: PathBuf,
    pub source_hash: blake3::Hash,
    pub byte: usize,
    pub label: String,
    pub message: Arc<str>,
}

#[derive(Default)]
pub(super) struct Messages {
    pub log: String,
    pub diagnostics: Vec<Diagnostic>,
    first_error: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum CargoMessage {
    CompilerMessage {
        message: CompilerMessage,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct CompilerMessage {
    message: String,
    code: Option<ErrorCode>,
    level: String,
    rendered: Option<String>,
    spans: Vec<Span>,
}

#[derive(Deserialize)]
struct ErrorCode {
    code: String,
}

impl CompilerMessage {
    fn summary(&self, location: Option<&Diagnostic>) -> Option<String> {
        let text = self.message.trim().lines().next()?;
        let code = self.code.as_ref().map(|c| c.code.as_str());
        let mut summary = match code {
            Some(code) => format!("{code}: {text}"),
            None => text.to_owned(),
        };
        if code == Some("E0463")
            && matches!(
                text,
                "can't find crate for `core`" | "can't find crate for `std`"
            )
        {
            summary.push_str(&format!(
                ". Check that the Rust target {TARGET} is installed."
            ));
        }
        if summary.len() > 240 {
            summary.truncate(summary.floor_char_boundary(240));
            summary.push('…');
        }
        if let Some(location) = location {
            summary.push_str(&format!(" ({})", location.label));
        }
        Some(summary)
    }
}

#[derive(Deserialize)]
struct Span {
    file_name: String,
    is_primary: bool,
    byte_start: usize,
    line_start: usize,
    column_start: usize,
}

impl Messages {
    pub fn failure_summary(&self) -> &str {
        self.first_error
            .as_deref()
            .unwrap_or("Cargo failed. See Build Output for details.")
    }

    pub fn append_compiler_output(
        &mut self,
        stream: impl Read,
        sources: Option<&SourceSnapshot>,
    ) -> io::Result<()> {
        let mut bytes = Vec::new();
        stream.take(MAX_BUILD_LOG + 1).read_to_end(&mut bytes)?;
        let mut rendered = String::new();
        let mut warnings = Vec::new();
        for row in bytes.split(|&byte| byte == b'\n') {
            let Ok(CargoMessage::CompilerMessage { message }) = serde_json::from_slice(row) else {
                continue;
            };
            if let Some(text) = &message.rendered {
                rendered.push_str(text);
            }
            let locations = match message.level.as_str() {
                "error" => &mut self.diagnostics,
                "warning" => &mut warnings,
                _ => continue,
            };
            let start = locations.len();
            if let Some(sources) = sources {
                let text = Arc::from(message.message.as_str());
                let is_warning = message.level == "warning";
                locations.extend(
                    message
                        .spans
                        .iter()
                        .filter_map(|span| span.location(sources, Arc::clone(&text), is_warning)),
                );
            }
            if message.level == "error" && self.first_error.is_none() {
                self.first_error = message.summary(locations.get(start));
            }
        }
        self.diagnostics.extend(warnings);
        let start = rendered.ceil_char_boundary(rendered.len().saturating_sub(LOG_TAIL as usize));
        if start > 0 {
            self.log.push_str("[Earlier compiler output omitted]\n");
        }
        self.log.push_str(&rendered[start..]);
        Ok(())
    }
}

impl Span {
    fn location(
        &self,
        sources: &SourceSnapshot,
        message: Arc<str>,
        is_warning: bool,
    ) -> Option<Diagnostic> {
        if !self.is_primary || self.line_start == 0 || self.column_start == 0 {
            return None;
        }
        let relative = Path::new(&self.file_name).strip_prefix("src").ok()?;
        let source_hash = if relative == Path::new("lib.rs") {
            blake3::hash(sources.entry.text.as_bytes())
        } else {
            sources
                .siblings
                .iter()
                .find(|(path, ..)| path == relative)?
                .1
        };
        Some(Diagnostic {
            is_warning,
            relative: relative.into(),
            source_hash,
            byte: self.byte_start,
            label: format!(
                "{}:{}:{}",
                self.file_name, self.line_start, self.column_start
            ),
            message,
        })
    }
}
