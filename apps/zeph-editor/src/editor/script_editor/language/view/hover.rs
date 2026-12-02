use std::{ops::Range, time::Instant};

use eframe::egui;

use super::{
    Language, ScriptDocument,
    definition::{name_at, name_character, source_byte_at},
};
use crate::editor::script_editor::language::hover::Section;

impl Language {
    pub(super) fn source_hover(
        &mut self,
        ui: &mut egui::Ui,
        open: &ScriptDocument,
        output: &egui::text_edit::TextEditOutput,
    ) {
        let pointed_byte = output
            .response
            .hover_pos()
            .and_then(|pos| source_byte_at(ui, output, &open.text, pos));
        if self.completion_reply(&open.text).is_none()
            && let Some(diagnostics) = &self.diagnostics
            && let Some(byte) = pointed_byte
            && let Some(item) = diagnostics
                .items
                .iter()
                .find(|item| item.bytes.contains(&byte))
        {
            self.hover.clear();
            egui::Tooltip::for_widget(&output.response)
                .at_pointer()
                .show(|ui| ui.label(&item.message));
            return;
        }
        let byte = pointed_byte.filter(|_| {
            !output.response.changed()
                && !self.completion_active()
                && ui.input(|input| {
                    input.focused && input.modifiers.is_none() && !input.pointer.any_down()
                })
        });
        if let Some(byte) = byte
            && let Some(detail) = self.property_at(open, byte)
        {
            egui::Tooltip::for_widget(&output.response)
                .at_pointer()
                .width(410.0)
                .show(|ui| ui.label(detail));
            self.hover.clear();
            return;
        }
        self.hover.observe(
            byte.filter(|_| self.hover_supported),
            |byte| span_at(open, byte),
            Instant::now(),
        );
        if let Some(content) = self.hover.content() {
            egui::Tooltip::for_widget(&output.response)
                .at_pointer()
                .width(410.0)
                .show(|ui| show(ui, content));
        }
    }
}

fn span_at(open: &ScriptDocument, byte: usize) -> Option<Range<usize>> {
    if !name_at(open, byte) {
        return None;
    }
    let text = &open.text;
    let start = text[..byte]
        .char_indices()
        .rev()
        .take_while(|&(_, ch)| name_character(ch))
        .last()
        .map_or(byte, |(start, _)| start);
    let end = byte
        + text[byte..]
            .find(|ch| !name_character(ch))
            .unwrap_or(text.len() - byte);
    Some(start..end)
}

fn show(ui: &mut egui::Ui, content: &[Section]) {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_rows = 14;
    let color = ui.visuals().text_color();
    for (index, section) in content.iter().enumerate() {
        let (text, style) = match section {
            Section::Code(text) => (text, egui::TextStyle::Monospace),
            Section::Text(text) => (text, egui::TextStyle::Body),
        };
        let format = egui::TextFormat {
            font_id: style.resolve(ui.style()),
            color,
            ..Default::default()
        };
        if index != 0 {
            job.append("\n\n", 0.0, format.clone());
        }
        job.append(text, 0.0, format);
    }
    ui.add(egui::Label::new(job).wrap().show_tooltip_when_elided(false));
}
