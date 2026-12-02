use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use eframe::egui;
use serde_json::{Value, json};

use super::{Language, OpenDocuments, Server, Source, Work};

#[cfg(test)]
mod tests;

const IDLE: Duration = Duration::from_millis(350);
const MAX_SECTIONS: usize = 8;
const MAX_TEXT_BYTES: usize = 2048;

#[derive(Default)]
pub(super) struct Hover {
    target: Option<Target>,
    in_flight: Option<Arc<AtomicBool>>,
}

struct Target {
    span: Range<usize>,
    cursor: usize,
    ready_at: Instant,
    response: Option<Vec<Section>>,
}

pub(super) struct Probe {
    revision: u64,
    cursor: usize,
    cancelled: Arc<AtomicBool>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Section {
    Code(String),
    Text(String),
}

impl Hover {
    pub(super) fn clear(&mut self) {
        self.target = None;
        if let Some(flag) = &self.in_flight {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn observe(
        &mut self,
        byte: Option<usize>,
        symbol: impl FnOnce(usize) -> Option<Range<usize>>,
        now: Instant,
    ) {
        if let Some(byte) = byte
            && self
                .target
                .as_ref()
                .is_some_and(|target| target.span.contains(&byte))
        {
            return;
        }
        self.clear();
        if let Some(cursor) = byte
            && let Some(span) = symbol(cursor)
        {
            self.target = Some(Target {
                span,
                cursor,
                ready_at: now + IDLE,
                response: None,
            });
        }
    }

    pub(super) fn receive(&mut self, response: Vec<Section>) {
        if let Some(flag) = self.in_flight.take()
            && !flag.load(Ordering::Relaxed)
            && let Some(target) = &mut self.target
        {
            target.response = Some(response);
        }
    }

    pub(super) fn content(&self) -> Option<&[Section]> {
        self.target
            .as_ref()?
            .response
            .as_deref()
            .filter(|content| !content.is_empty())
    }
}

impl Language {
    pub(super) fn reset_hover_worker(&mut self) {
        self.hover.clear();
        self.hover = Hover::default();
        self.hover_supported = false;
    }

    pub(super) fn update_hover(&mut self, ctx: &egui::Context, now: Instant) {
        if !self.hover_supported
            || self.token_revision != Some(self.revision)
            || self.hover.in_flight.is_some()
        {
            return;
        }
        let Some(target) = &self.hover.target else {
            return;
        };
        if target.response.is_some() {
            return;
        }
        if target.ready_at > now {
            ctx.request_repaint_after(target.ready_at - now);
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        if self.submit(
            Work::Hover(Probe {
                revision: self.revision,
                cursor: target.cursor,
                cancelled: cancelled.clone(),
            }),
            ctx,
        ) {
            self.hover.in_flight = Some(cancelled);
        }
    }
}

pub(super) fn lookup(
    server: &mut Server,
    open: &OpenDocuments,
    probe: Probe,
) -> anyhow::Result<Vec<Section>> {
    let Some((uri, revision)) = &open.active else {
        return Ok(Vec::new());
    };
    if *revision != probe.revision || probe.cancelled.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let Some(position) = open
        .sources
        .get(uri)
        .and_then(|text| Source::new(text).position(probe.cursor))
    else {
        return Ok(Vec::new());
    };
    let response = server.request_hover(
        json!({"textDocument": {"uri": uri.as_str()}, "position": position}),
        &probe.cancelled,
    )?;
    Ok(content(&response))
}

fn content(response: &Value) -> Vec<Section> {
    let contents = &response["contents"];
    let mut output = Vec::new();
    let mut remaining = MAX_TEXT_BYTES;
    for item in contents
        .as_array()
        .map_or_else(|| std::slice::from_ref(contents), |array| array.as_slice())
        .iter()
        .take(MAX_SECTIONS)
    {
        let (text, format) = if let Some(text) = item.as_str() {
            (text, "markdown")
        } else if let Some(text) = item["value"].as_str() {
            let format = match item["kind"].as_str() {
                Some("markdown") => "markdown",
                Some("plaintext") => "plaintext",
                _ if item["language"].is_string() => "code",
                _ => continue,
            };
            (text, format)
        } else {
            continue;
        };
        let text = &text[..text.floor_char_boundary(remaining)];
        remaining -= text.len();
        if format == "markdown" {
            markdown(text, &mut output);
        } else {
            push(&mut output, text, format == "code");
        }
        if remaining == 0 || output.len() == MAX_SECTIONS {
            break;
        }
    }
    output
}

fn markdown(text: &str, output: &mut Vec<Section>) {
    let mut fence = None;
    let mut section = String::new();
    for line in text.lines() {
        let delimiter = line.trim_start();
        let marker = delimiter
            .chars()
            .next()
            .filter(|ch| matches!(ch, '`' | '~'));
        let marker = marker.map(|ch| (ch, delimiter.chars().take_while(|&c| c == ch).count()));
        if let Some((ch, count)) = marker
            && count >= 3
            && fence.is_none_or(|(open, width)| {
                ch == open && count >= width && delimiter[count..].trim().is_empty()
            })
        {
            push(output, &section, fence.is_some());
            section.clear();
            fence = if fence.is_some() { None } else { marker };
            continue;
        }
        if fence.is_none() && line.trim() == "---" {
            continue;
        }
        section.push_str(line);
        section.push('\n');
    }
    push(output, &section, fence.is_some());
}

fn push(output: &mut Vec<Section>, text: &str, code: bool) {
    let text = if code {
        text.trim_matches('\n')
    } else {
        text.trim()
    };
    if text.trim().is_empty() || output.len() == MAX_SECTIONS {
        return;
    }
    let text = text
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect();
    output.push(if code {
        Section::Code(text)
    } else {
        Section::Text(text)
    });
}
