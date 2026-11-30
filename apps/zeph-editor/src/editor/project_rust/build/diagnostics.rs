use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::Deserialize;

use super::{LOG_TAIL, MAX_BUILD_LOG, SourceSnapshot};

const MAX_LOCATIONS: usize = 32;

#[derive(Clone)]
pub(in crate::editor) struct Diagnostic {
    pub relative: PathBuf,
    pub source_hash: blake3::Hash,
    pub byte: usize,
    pub label: String,
    pub message: String,
}

#[derive(Default)]
pub(super) struct Messages {
    pub log: String,
    pub diagnostics: Vec<Diagnostic>,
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
    level: String,
    rendered: Option<String>,
    spans: Vec<Span>,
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
    pub fn append_compiler_output(
        &mut self,
        stream: impl Read,
        sources: Option<&SourceSnapshot>,
    ) -> io::Result<()> {
        let mut bytes = Vec::new();
        stream.take(MAX_BUILD_LOG + 1).read_to_end(&mut bytes)?;
        let mut rendered = String::new();
        for row in bytes.split(|&byte| byte == b'\n') {
            let Ok(CargoMessage::CompilerMessage { message }) = serde_json::from_slice(row) else {
                continue;
            };
            if let Some(text) = &message.rendered {
                rendered.push_str(text);
            }
            if let Some(sources) = sources
                && matches!(message.level.as_str(), "error" | "warning")
                && self.diagnostics.len() < MAX_LOCATIONS
            {
                let remaining = MAX_LOCATIONS - self.diagnostics.len();
                self.diagnostics.extend(
                    message
                        .spans
                        .iter()
                        .filter_map(|span| span.location(sources, &message.message))
                        .take(remaining),
                );
            }
        }
        let start = rendered.ceil_char_boundary(rendered.len().saturating_sub(LOG_TAIL as usize));
        if start > 0 {
            self.log.push_str("[Earlier compiler output omitted]\n");
        }
        self.log.push_str(&rendered[start..]);
        Ok(())
    }
}

impl Span {
    fn location(&self, sources: &SourceSnapshot, message: &str) -> Option<Diagnostic> {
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
            relative: relative.into(),
            source_hash,
            byte: self.byte_start,
            label: format!(
                "{}:{}:{}",
                self.file_name, self.line_start, self.column_start
            ),
            message: message.into(),
        })
    }
}
