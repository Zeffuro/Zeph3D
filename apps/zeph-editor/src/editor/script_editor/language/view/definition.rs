use eframe::egui::{self, Context, CursorIcon, Event, Modifiers, PointerButton, TextEdit};

use super::{Language, ScriptDocument, TokenKind, char_to_byte, lexical, rust_lexical, source_id};

impl Language {
    pub(super) fn definition_input(
        &mut self,
        ui: &egui::Ui,
        open: &ScriptDocument,
        output: &egui::text_edit::TextEditOutput,
        keyboard: bool,
    ) {
        if !self.can_define(&open.text) || output.response.changed() {
            return;
        }
        if keyboard {
            self.define_at_caret(ui.ctx(), open);
            return;
        }
        let clicked = output.response.clicked_by(PointerButton::Primary)
            && ui.input(|input| {
                input.events.iter().rev().find_map(|event| match event {
                    Event::PointerButton {
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers,
                        ..
                    } => Some(definition_modifiers(*modifiers)),
                    _ => None,
                }) == Some(true)
            });
        let hover = ui.input(|input| definition_modifiers(input.modifiers));
        if !clicked && !hover {
            return;
        }
        let Some(pointer) = (if clicked {
            output.response.interact_pointer_pos()
        } else {
            output.response.hover_pos()
        }) else {
            return;
        };
        if let Some(byte) =
            source_byte_at(ui, output, &open.text, pointer).filter(|&byte| name_at(open, byte))
        {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            if clicked {
                self.define_at(byte, ui.ctx());
            }
        }
    }

    pub(in crate::editor::script_editor) fn define_at_caret(
        &mut self,
        ctx: &Context,
        open: &ScriptDocument,
    ) {
        let Some(caret) = TextEdit::load_state(ctx, source_id(open, open.revision))
            .and_then(|state| state.cursor.char_range())
            .and_then(|range| char_to_byte(&open.text, range.primary.index.0))
        else {
            self.definition_not_found();
            return;
        };
        if name_at(open, caret) {
            self.define_at(caret, ctx);
        } else if let Some((previous, _)) = open.text[..caret].char_indices().next_back()
            && name_at(open, previous)
        {
            self.define_at(previous, ctx);
        } else {
            self.definition_not_found();
        }
    }
}

fn definition_modifiers(modifiers: Modifiers) -> bool {
    modifiers.ctrl && !modifiers.alt && !modifiers.shift && !modifiers.mac_cmd
}

pub(super) fn source_byte_at(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    source: &str,
    pointer: egui::Pos2,
) -> Option<usize> {
    if !ui.clip_rect().contains(pointer) || !output.text_clip_rect.contains(pointer) {
        return None;
    }
    let local = pointer - output.galley_pos;
    let galley = &output.galley;
    let nearest = galley.cursor_from_pos(local);
    let edge = galley.pos_from_cursor(nearest);
    let index = if local.x < edge.left() {
        nearest.index.0.checked_sub(1)?
    } else {
        nearest.index.0
    };
    let end = galley.pos_from_cursor(egui::text::CCursor::new(index + 1));
    if !edge.y_range().contains(local.y) || local.x >= end.left() {
        return None;
    }
    char_to_byte(source, index)
}

pub(super) fn name_character(character: char) -> bool {
    character == '_' || character.is_alphanumeric()
}

pub(super) fn name_at(open: &ScriptDocument, byte: usize) -> bool {
    let source = &open.text;
    if !source[byte..].starts_with(name_character) {
        return false;
    }
    let is_non_code = |token: super::Token| {
        token.bytes.contains(&byte) && matches!(token.kind, TokenKind::Comment | TokenKind::Literal)
    };
    if open.is_luau() {
        !lexical::tokens(source)
            .take_while(|token| token.bytes.start <= byte)
            .any(is_non_code)
    } else {
        !rust_lexical::tokens(source)
            .take_while(|token| token.bytes.start <= byte)
            .any(is_non_code)
    }
}
