use eframe::egui::{self, Key, Modifiers};
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

use super::{
    Language, ScriptDocument,
    outline_symbols::{RETURNED_FUNCTION, Symbol, symbols},
    source_id,
};

#[derive(Default)]
pub(in crate::editor::script_editor::language) struct Outline {
    document: Option<u64>,
    revision: Option<u64>,
    query: String,
    symbols: Vec<Symbol>,
    matches: Vec<usize>,
    selected: usize,
}

impl Outline {
    fn refresh(&mut self, open: &ScriptDocument, revision: u64) {
        if self.document != Some(open.revision) {
            *self = Self {
                document: Some(open.revision),
                ..Self::default()
            };
        }
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            self.symbols = if open.text.len() <= MAX_SCRIPT_SOURCE_BYTES {
                symbols(&open.text, open.is_luau())
            } else {
                Vec::new()
            };
            self.filter();
        }
    }

    fn filter(&mut self) {
        let query = self.query.to_lowercase();
        self.matches.clear();
        self.matches.extend(
            self.symbols
                .iter()
                .enumerate()
                .filter_map(|(index, symbol)| {
                    let name = symbol.name.to_lowercase();
                    query
                        .split_whitespace()
                        .all(|word| name.contains(word))
                        .then_some(index)
                }),
        );
        self.selected = 0;
    }
}

impl Language {
    pub(in crate::editor::script_editor) fn outline_shortcut(
        &self,
        ui: &egui::Ui,
        open: &ScriptDocument,
    ) -> bool {
        let id = source_id(open, open.revision);
        ui.memory(|memory| memory.has_focus(id) || memory.has_focus(id.with("function-filter")))
            && ui.input_mut(|input| input.consume_key(Modifiers::CTRL | Modifiers::ALT, Key::F))
    }

    pub(in crate::editor::script_editor) fn show_outline(
        &mut self,
        ui: &mut egui::Ui,
        open: &ScriptDocument,
        focus: bool,
    ) {
        if focus {
            self.close_completions();
        }
        let source = source_id(open, open.revision);
        let filter = source.with("function-filter");
        let outline = &mut self.outline;
        outline.refresh(open, self.revision);
        if focus {
            outline.selected = 0;
            ui.memory_mut(|memory| memory.request_focus(filter));
        }
        let (focused, was_focused) = ui.memory(|memory| {
            (
                memory.has_focus(filter),
                memory.had_focus_last_frame(filter),
            )
        });
        let (enter, escape, up, down) = ui.input_mut(|input| {
            (
                focused && input.consume_key(Modifiers::NONE, Key::Enter),
                (focused || was_focused) && input.consume_key(Modifiers::NONE, Key::Escape),
                focused && input.consume_key(Modifiers::NONE, Key::ArrowUp),
                focused && input.consume_key(Modifiers::NONE, Key::ArrowDown),
            )
        });
        let changed = ui
            .add(
                egui::TextEdit::singleline(&mut outline.query)
                    .id(filter)
                    .hint_text("Filter functions")
                    .desired_width(ui.available_width())
                    .char_limit(128),
            )
            .changed();
        if changed {
            outline.filter();
        }
        if escape {
            ui.memory_mut(|memory| memory.request_focus(source));
        }
        if outline.matches.is_empty() {
            ui.weak(if outline.symbols.is_empty() {
                "No functions found"
            } else {
                "No matching functions"
            });
            return;
        }
        if up {
            outline.selected = outline.selected.saturating_sub(1);
        } else if down {
            outline.selected = (outline.selected + 1).min(outline.matches.len() - 1);
        }
        let mut jump = enter.then(|| outline.symbols[outline.matches[outline.selected]].byte);
        let height = ui.spacing().interact_size.y;
        let item_step = height + ui.spacing().item_spacing.y;
        let mut scroll = egui::ScrollArea::vertical().id_salt(filter);
        if focus || changed {
            scroll = scroll.vertical_scroll_offset(0.0);
        } else if up || down {
            scroll = scroll.vertical_scroll_offset(
                (outline.selected as f32 * item_step - ui.available_height() * 0.5).max(0.0),
            );
        }
        scroll.show_rows(ui, height, outline.matches.len(), |ui, rows| {
            for row in rows {
                let index = outline.matches[row];
                let symbol = &outline.symbols[index];
                let selected = if focused {
                    row == outline.selected
                } else {
                    self.caret == Some(symbol.byte)
                };
                let (label, tooltip) = if symbol.name == RETURNED_FUNCTION {
                    (
                        symbol.name.clone(),
                        format!(
                            "Line {}. An anonymous function returned by a Luau return statement.",
                            symbol.line
                        ),
                    )
                } else {
                    let text = format!("{}  {}", symbol.line, symbol.name);
                    (text.clone(), text)
                };
                if ui
                    .add_sized(
                        [ui.available_width(), height],
                        egui::Button::selectable(selected, &label).truncate(),
                    )
                    .on_hover_text(tooltip)
                    .clicked()
                {
                    jump = Some(symbol.byte);
                }
            }
        });
        if let Some(byte) = jump {
            self.navigation.jump(open.revision, byte);
        }
    }
}
