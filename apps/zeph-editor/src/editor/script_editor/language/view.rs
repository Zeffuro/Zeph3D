use std::{ops::Range, path::Path, sync::Arc};

use eframe::egui::{self, Color32, Key, Modifiers, TextEdit, TextStyle};
use zeph_asset::MAX_SCRIPT_SOURCE_BYTES;

use super::{
    Analysis, Language, ServerProject,
    diagnostics::{Mark, Severity},
    protocol::{Token, TokenKind},
};
use crate::editor::script_editor::ScriptDocument;

mod brackets;
mod completion;
mod definition;
mod hover;
pub(super) mod lexical;
mod minimap;
mod navigation;
mod outline;
mod outline_symbols;
mod problems;
mod property_declarations;
mod property_help;
mod property_ids;
mod rust_completion;
mod rust_lexical;
mod shader_diagnostics;
mod wgsl;

pub(super) use navigation::Navigation;
pub(super) use outline::Outline;
pub(super) use property_help::Catalog as PropertyCatalog;
pub(super) use shader_diagnostics::ShaderDiagnostics;

#[cfg(test)]
mod tests;

impl Language {
    pub(in crate::editor::script_editor) fn valid_luau_rename_name(name: &str) -> bool {
        let mut bytes = name.bytes();
        bytes
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            && !lexical::reserved_word(name)
    }

    pub(in crate::editor::script_editor) fn prepare_rust_tools(
        &mut self,
        ctx: &egui::Context,
        root: &Path,
    ) {
        self.use_rust_crate(root, ctx);
        self.poll();
    }

    pub(in crate::editor::script_editor) fn rust_tools_button(
        &mut self,
        ui: &mut egui::Ui,
        root: &Path,
    ) -> bool {
        if self.worker.is_some() {
            if ui
                .button("Rust Tools On")
                .on_hover_text(
                    "Complete Rust names across this crate. Click to stop rust-analyzer.",
                )
                .clicked()
            {
                self.rust_enabled = Some(false);
                self.worker = None;
                self.reset_hover_worker();
                self.invalidate(true);
                return true;
            }
        } else if ui
            .button("Enable Rust Tools")
            .on_hover_text("Start rust-analyzer for this Rust script.")
            .clicked()
        {
            self.rust_enabled = Some(true);
            self.start_worker(Ok(ServerProject::Rust(root.to_owned())), ui.ctx());
            return true;
        }
        false
    }

    pub(in crate::editor::script_editor) fn prepare_luau_tools(
        &mut self,
        ctx: &egui::Context,
        root: Option<&Path>,
    ) {
        if let Some(root) = root {
            self.start_bundled(root, ctx);
        }
        self.poll();
    }

    pub(in crate::editor::script_editor) fn luau_tools_button(
        &mut self,
        ui: &mut egui::Ui,
        root: Option<&Path>,
    ) -> bool {
        if self.worker.is_some() {
            let help = if cfg!(feature = "luau") {
                "Suggestions appear as you type. Tab accepts an inline suggestion. Ctrl+Space opens the completion list. Annotate an attached callback with ZephEntityUpdate to type its arguments. Click to stop the language server."
            } else {
                "Suggestions appear as you type. Tab accepts an inline suggestion. Ctrl+Space opens the completion list. Click to stop the language server."
            };
            if ui.button("Luau Tools On").on_hover_text(help).clicked() {
                self.worker = None;
                self.reset_hover_worker();
                self.invalidate(true);
                return true;
            }
        } else if let Some(root) = root
            && ui.button("Enable Luau Tools").clicked()
        {
            self.start(root, ui.ctx());
            return true;
        }
        false
    }

    pub(in crate::editor::script_editor) fn edit(
        &mut self,
        ui: &mut egui::Ui,
        open: &mut ScriptDocument,
        load_revision: u64,
    ) -> egui::AtomLayoutResponse {
        let id = source_id(open, load_revision);
        let jump = self
            .navigation
            .take_jump(load_revision)
            .and_then(|byte| open.text.get(..byte))
            .map(|prefix| egui::text::CCursor::new(prefix.chars().count()));
        if let Some(cursor) = jump {
            self.definition.clear();
            self.close_completions();
            let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
            state.store(ui.ctx(), id);
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        if super::super::files::Kind::of(&open.id) == super::super::files::Kind::Wgsl {
            let delay = self.diagnostic_idle();
            let revision = open.revision;
            self.shader_diagnostics.poll(ui.ctx(), open, delay);
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _| {
                let source = text.as_str();
                let marks = self.shader_diagnostics.marks(revision, source);
                let job = shader_layout(ui, source, marks, self.bracket_colors.unwrap_or(true));
                ui.fonts_mut(|fonts| fonts.layout_job(job))
            };
            let output = source_field(ui, id, &mut open.text, &mut layouter, jump);
            if jump.is_some() {
                output.response.request_focus();
                ui.ctx().request_repaint();
            }
            if output.response.changed() {
                self.invalidate(false);
                self.shader_diagnostics.poll(ui.ctx(), open, delay);
            }
            return output.response;
        }
        let focused = ui.memory(|memory| memory.has_focus(id));
        let define = focused
            && self.can_define(&open.text)
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::F12));
        let is_luau = open.is_luau();
        if let Some(root) = open.rust_crate_dir() {
            self.use_rust_crate(root, ui.ctx());
        }
        let enabled = !is_luau || self.worker.is_some();
        let completing = self.completion_active();
        let mut accept = None;
        let mut manual = false;
        let mut moved = false;
        let typed = ui.input(|input| {
            input.events.iter().any(|event| matches!(event,
                egui::Event::Text(text) if text.ends_with(|ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | ':'))
            ))
        });
        if focused {
            manual = ui.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::Space));
            if completing && !manual {
                let inline = self.inline_completion(&open.text);
                ui.input_mut(|input| {
                    if input.consume_key(Modifiers::NONE, Key::Escape) {
                        self.close_completions();
                        return;
                    }
                    let Some(count) = self
                        .completion_reply(&open.text)
                        .map(|reply| reply.completions.len())
                    else {
                        return;
                    };
                    let list = inline.is_none() || count > 1;
                    if list {
                        let up = input.consume_key(Modifiers::NONE, Key::ArrowUp);
                        let down = input.consume_key(Modifiers::NONE, Key::ArrowDown);
                        if up || down {
                            let selected = inline.unwrap_or(self.selected);
                            self.selected = if up {
                                selected.saturating_sub(1)
                            } else {
                                (selected + 1).min(count - 1)
                            };
                            self.completion_menu = true;
                            moved = true;
                        }
                    }
                    if input.consume_key(Modifiers::NONE, Key::Tab)
                        || (list && input.consume_key(Modifiers::NONE, Key::Enter))
                    {
                        accept = Some(if moved {
                            self.selected
                        } else {
                            inline.unwrap_or(self.selected)
                        });
                    }
                });
            }
        }
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap_width: f32| {
            let source = text.as_str();
            let matching = self
                .reply
                .as_ref()
                .filter(|reply| source == reply.source.as_ref());
            let (tokens, marks) = matching
                .map(|reply| {
                    let marks = self
                        .diagnostics
                        .as_ref()
                        .map_or(&[][..], |result| &result.marks);
                    (reply.tokens.as_slice(), marks)
                })
                .unwrap_or_default();
            let bracket_colors = self.bracket_colors.unwrap_or(true);
            let job = if is_luau {
                layout_source(ui, source, tokens, marks, bracket_colors)
            } else {
                layout_tokens(
                    ui,
                    source,
                    tokens,
                    marks,
                    rust_lexical::tokens(source),
                    bracket_colors,
                    property_declarations::rust_header_start(source),
                )
            };
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let mut output = source_field(ui, id, &mut open.text, &mut layouter, jump);
        if jump.is_some() {
            output.response.request_focus();
            ui.ctx().request_repaint();
        }
        let changed = output.response.changed();
        let range = output.cursor_range.filter(|cursor| cursor.is_empty());
        let caret = range.and_then(|cursor| char_to_byte(&open.text, cursor.primary.index.into()));
        if changed {
            self.invalidate(false);
        } else if caret != self.caret || (!focused && !output.response.has_focus()) {
            self.close_completions();
            self.definition.clear();
        }
        self.caret = caret;
        self.definition_input(ui, open, &output, define);
        if output.response.has_focus()
            && let Some(caret) = caret
        {
            let property = (manual || changed) && self.complete_property_id(open, caret);
            if property {
                ui.ctx().request_repaint();
            } else if enabled && is_luau {
                if manual {
                    if completion::in_code(&open.text, caret) {
                        self.complete_at(caret);
                    }
                } else if changed
                    && typed
                    && let Some(immediate) = completion::trigger(&open.text, caret)
                {
                    self.complete_after_typing(caret, immediate);
                }
            } else if !is_luau {
                if manual {
                    self.complete_at(caret);
                } else if changed
                    && typed
                    && rust_completion::trigger(&open.text, caret, self.worker.is_some())
                {
                    self.complete_after_typing(caret, false);
                }
                if self.worker.is_none() {
                    self.complete_rust_if_ready(&open.text, ui.ctx());
                }
            }
        }
        self.source_hover(ui, open, &output);
        if !changed
            && (focused || output.response.has_focus())
            && let Some(reply) = self.completion_reply(&open.text)
            && let Some(cursor) = range
        {
            let cursor = output
                .galley
                .pos_from_cursor(cursor.primary)
                .translate(output.galley_pos.to_vec2());
            let inline = self.inline_completion(&open.text);
            if let Some(index) = inline
                && output.text_clip_rect.contains(cursor.center())
            {
                completion::paint_inline(
                    ui,
                    &reply.completions[index],
                    cursor,
                    output.text_clip_rect,
                );
            }
            let clicked = (output.text_clip_rect.contains(cursor.left_bottom())
                && (inline.is_none() || reply.completions.len() > 1))
                .then(|| {
                    self.suggestions(
                        ui,
                        id,
                        cursor.left_bottom(),
                        inline.unwrap_or(self.selected),
                        moved,
                    )
                })
                .flatten();
            if let Some(index) = clicked.or(accept)
                && let Some(item) = reply.completions.get(index)
                && open.text.len() - item.range.len() + item.text.len() <= MAX_SCRIPT_SOURCE_BYTES
            {
                let end = open.text[..item.range.start].chars().count() + item.text.chars().count();
                let before = output.state.cursor.char_range().unwrap_or_default();
                let mut undoer = output.state.undoer();
                undoer.add_undo(&(before, open.text.clone()));
                open.text.replace_range(item.range.clone(), &item.text);
                let caret = egui::text::CCursorRange::one(egui::text::CCursor::new(end));
                undoer.add_undo(&(caret, open.text.clone()));
                output.state.cursor.set_char_range(Some(caret));
                output.state.set_undoer(undoer);
                output.state.store(ui.ctx(), id);
                output.response.request_focus();
                output.response.mark_changed();
                self.invalidate(false);
                ui.ctx().request_repaint();
            }
        }
        if self.worker.is_some() {
            self.update(&open.path, &open.text, ui.ctx());
        }
        // Egui routes Escape to focus handling before widgets process input.
        if self.completion_active() && output.response.has_focus() {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                );
            });
        }
        output.response
    }

    fn completion_active(&self) -> bool {
        self.property_reply.is_some()
            || self.pending_completion.is_some()
            || self.requested_cursor.is_some()
    }

    fn completion_reply(&self, source: &str) -> Option<&Analysis> {
        let caret = self.caret?;
        if let Some(reply) = &self.property_reply {
            return (reply.revision == self.revision
                && reply.cursor == Some(caret)
                && source == reply.source.as_ref())
            .then_some(reply);
        }
        let reply = self.reply.as_ref()?;
        (reply.revision == self.revision
            && reply.cursor == Some(caret)
            && self.requested_cursor == Some((self.revision, caret))
            && !reply.completions.is_empty()
            && source == reply.source.as_ref())
        .then_some(reply)
    }

    fn inline_completion(&self, source: &str) -> Option<usize> {
        if self.completion_menu {
            return None;
        }
        let reply = self.completion_reply(source)?;
        completion::inline_index(&reply.completions, source, reply.cursor?)
    }

    fn suggestions(
        &self,
        ui: &egui::Ui,
        id: egui::Id,
        anchor: egui::Pos2,
        selected: usize,
        moved: bool,
    ) -> Option<usize> {
        let reply = self.property_reply.as_ref().or(self.reply.as_ref())?;
        let bounds = ui.ctx().content_rect();
        let width = 270.0_f32.min(bounds.width());
        let anchor = egui::pos2(
            anchor.x.min(bounds.right() - width),
            anchor.y.min(bounds.bottom() - 162.0).max(bounds.top()),
        );
        egui::Area::new(id.with("completions"))
            .order(egui::Order::Foreground)
            .fixed_pos(anchor)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        ui.set_width(width);
                        egui::ScrollArea::vertical()
                            .max_height(155.0)
                            .show(ui, |ui| {
                                let mut clicked = None;
                                for (index, item) in reply.completions.iter().enumerate() {
                                    let response = ui.selectable_label(
                                        index == selected,
                                        egui::RichText::new(&item.label).monospace(),
                                    );
                                    if moved && index == selected {
                                        response.scroll_to_me(None);
                                    }
                                    let response = if let Some(detail) = &item.detail {
                                        response.on_hover_text(detail)
                                    } else {
                                        response
                                    };
                                    if response.clicked() {
                                        clicked = Some(index);
                                    }
                                }
                                clicked
                            })
                            .inner
                    })
                    .inner
            })
            .inner
    }
}

pub(in crate::editor::script_editor) fn source_id(
    open: &ScriptDocument,
    load_revision: u64,
) -> egui::Id {
    egui::Id::new(("luau-source", &open.path, load_revision))
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl Language {
    pub(in crate::editor::script_editor) fn insert_shortcut(
        &self,
        ui: &mut egui::Ui,
        open: &ScriptDocument,
    ) -> bool {
        ui.memory(|memory| memory.has_focus(source_id(open, open.revision)))
            && ui.input_mut(|input| input.consume_key(Modifiers::ALT, Key::Enter))
    }

    pub(in crate::editor::script_editor) fn can_insert_hook(source: &str) -> bool {
        comment_only(source, lexical::tokens(source))
    }

    pub(in crate::editor::script_editor) fn luau_content_start(source: &str) -> usize {
        let mut end = source.len() - source.trim_start_matches('\u{feff}').len();
        for token in lexical::tokens(source) {
            if token.kind != TokenKind::Comment || !source[end..token.bytes.start].trim().is_empty()
            {
                break;
            }
            end = token.bytes.end;
        }
        let whitespace = &source[end..source.len() - source[end..].trim_start().len()];
        end + whitespace.rfind('\n').map_or(0, |index| index + 1)
    }

    pub(in crate::editor::script_editor) fn can_insert_rust_hook(source: &str) -> bool {
        comment_only(source, rust_lexical::tokens(source))
    }

    pub(in crate::editor::script_editor) fn rust_property_header_start(source: &str) -> usize {
        property_declarations::rust_header_start(source)
    }

    pub(in crate::editor::script_editor) fn has_rust_declaration(source: &str, name: &str) -> bool {
        let mut tokens = rust_lexical::tokens(source).peekable();
        while let Some(token) = tokens.next() {
            if token.kind != TokenKind::Keyword
                || !matches!(
                    &source[token.bytes.clone()],
                    "fn" | "const" | "static" | "struct" | "enum" | "mod" | "type"
                )
            {
                continue;
            }
            let mut end = token.bytes.end;
            while let Some(comment) = tokens.peek().filter(|next| {
                next.kind == TokenKind::Comment && source[end..next.bytes.start].trim().is_empty()
            }) {
                end = comment.bytes.end;
                tokens.next();
            }
            let tail = source[end..].trim_start();
            let tail = tail.strip_prefix("mut ").unwrap_or(tail).trim_start();
            let tail = tail.strip_prefix("r#").unwrap_or(tail);
            if tail.strip_prefix(name).is_some_and(|rest| {
                rest.chars()
                    .next()
                    .is_none_or(|ch| ch != '_' && !ch.is_alphanumeric())
            }) {
                return true;
            }
        }
        false
    }

    pub(in crate::editor::script_editor) fn insert_source(
        &mut self,
        ctx: &egui::Context,
        open: &mut ScriptDocument,
        offset: usize,
        text: &str,
    ) {
        self.replace_source(ctx, open, offset..offset, text);
    }
}

impl Language {
    pub(in crate::editor::script_editor) fn replace_source(
        &mut self,
        ctx: &egui::Context,
        open: &mut ScriptDocument,
        range: Range<usize>,
        text: &str,
    ) {
        let id = source_id(open, open.revision);
        let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
        let before = state.cursor.char_range().unwrap_or_default();
        let mut undoer = state.undoer();
        undoer.add_undo(&(before, open.text.clone()));
        let end = range.start + text.len();
        open.text.replace_range(range, text);
        let caret = egui::text::CCursorRange::one(egui::text::CCursor::new(
            open.text[..end].chars().count(),
        ));
        undoer.add_undo(&(caret, open.text.clone()));
        state.cursor.set_char_range(Some(caret));
        state.set_undoer(undoer);
        state.store(ctx, id);
        self.invalidate(false);
        self.navigation.jump(open.revision, end);
        #[cfg(feature = "luau")]
        if open.is_luau() {
            open.defer_syntax(std::time::Instant::now());
        }
        ctx.request_repaint();
    }
}

#[cfg(any(feature = "luau", feature = "wasm"))]
fn comment_only(source: &str, tokens: impl Iterator<Item = Token>) -> bool {
    let mut end = 0;
    for token in tokens {
        if token.kind != TokenKind::Comment || !source[end..token.bytes.start].trim().is_empty() {
            return false;
        }
        end = token.bytes.end;
    }
    source[end..].trim().is_empty()
}

fn source_field(
    ui: &mut egui::Ui,
    id: egui::Id,
    text: &mut String,
    layouter: &mut impl FnMut(&egui::Ui, &dyn egui::TextBuffer, f32) -> Arc<egui::text::Galley>,
    reveal_caret: Option<egui::text::CCursor>,
) -> egui::text_edit::TextEditOutput {
    let font = TextStyle::Monospace.resolve(ui.style());
    let (digit_width, row_height) =
        ui.fonts_mut(|fonts| (fonts.glyph_width(&font, '0'), fonts.row_height(&font)));
    let (_, pane) = ui.allocate_space(ui.available_size_before_wrap().max(egui::Vec2::ZERO));
    let lines = text.bytes().filter(|&byte| byte == b'\n').count() + 1;
    let digits = lines.ilog10() + 1;
    let gutter_width = (digits.max(3) as f32 * digit_width + 16.0).min(pane.width() * 0.4);
    let split = pane.left() + gutter_width;
    let map = minimap::panel_rect(pane);
    let source_right = map.map_or(pane.right(), |rect| rect.left());
    let source_rect = egui::Rect::from_min_max(
        egui::pos2(split, pane.top()),
        egui::pos2(source_right, pane.bottom()),
    );
    ui.painter()
        .rect_filled(pane, 0.0, ui.visuals().text_edit_bg_color());
    let mut source_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("source-pane"))
            .max_rect(source_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    source_ui.set_clip_rect(ui.clip_rect().intersect(source_rect));
    let area = egui::ScrollArea::both()
        .id_salt(id.with("scroll"))
        .auto_shrink([false, false])
        .animated(false)
        .min_scrolled_width(0.0)
        .min_scrolled_height(0.0)
        .show(&mut source_ui, |ui| {
            let margin = egui::Margin::symmetric(8, 4);
            let height = (ui.available_height() - margin.sum().y).max(0.0);
            let output = TextEdit::multiline(text)
                .id(id)
                .code_editor()
                .frame(egui::Frame::new().inner_margin(margin))
                .desired_width(ui.available_width())
                .desired_rows((height / row_height).floor() as usize)
                .char_limit(MAX_SCRIPT_SOURCE_BYTES)
                .layouter(layouter)
                .show(ui);
            if let Some(cursor) = reveal_caret {
                let cursor = output.cursor_range.map_or(cursor, |range| range.primary);
                let cursor = output
                    .galley
                    .pos_from_cursor(cursor)
                    .translate(output.galley_pos.to_vec2());
                ui.scroll_to_rect(cursor, None);
            }
            output
        });
    let gutter = egui::Rect::from_min_max(pane.min, egui::pos2(split, pane.bottom()));
    paint_gutter(ui, gutter, area.inner_rect, &area.inner, font);
    if let Some(rect) = map {
        minimap::show(ui, id, rect, &area);
    }
    area.inner
}

fn paint_gutter(
    ui: &egui::Ui,
    gutter: egui::Rect,
    viewport: egui::Rect,
    output: &egui::text_edit::TextEditOutput,
    font: egui::FontId,
) {
    let visuals = ui.visuals();
    let painter = ui.painter().with_clip_rect(gutter);
    painter.rect_filled(gutter, 0.0, visuals.widgets.inactive.bg_fill);
    painter.vline(
        gutter.right() - 0.5,
        gutter.y_range(),
        visuals.widgets.inactive.bg_stroke,
    );
    let numbers = gutter.intersect(egui::Rect::from_x_y_ranges(
        gutter.x_range(),
        viewport.y_range(),
    ));
    let painter = painter.with_clip_rect(numbers);
    let offset = output.galley_pos.y;
    let rows = &output.galley.rows;
    let first = rows.partition_point(|row| row.rect().bottom() + offset <= numbers.top());
    for (index, row) in rows.iter().enumerate().skip(first) {
        let rect = row.rect();
        if rect.top() + offset >= numbers.bottom() {
            break;
        }
        painter.text(
            egui::pos2(gutter.right() - 8.0, rect.center().y + offset),
            egui::Align2::RIGHT_CENTER,
            (index + 1).to_string(),
            font.clone(),
            visuals.weak_text_color(),
        );
    }
}

#[cfg(any(feature = "wasm", test))]
pub(in crate::editor::script_editor) fn snippet_layout(
    ui: &egui::Ui,
    source: &str,
    rust: bool,
    bracket_colors: bool,
) -> egui::text::LayoutJob {
    let mut job = if rust {
        layout_tokens(
            ui,
            source,
            &[],
            &[],
            rust_lexical::tokens(source),
            bracket_colors,
            0,
        )
    } else {
        layout_source(ui, source, &[], &[], bracket_colors)
    };
    job.wrap.max_width = f32::INFINITY;
    job.wrap.break_anywhere = false;
    job
}

fn layout_source(
    ui: &egui::Ui,
    source: &str,
    tokens: &[Token],
    marks: &[Mark],
    color_brackets: bool,
) -> egui::text::LayoutJob {
    layout_tokens(
        ui,
        source,
        tokens,
        marks,
        lexical::tokens(source),
        color_brackets,
        0,
    )
}

fn shader_layout(
    ui: &egui::Ui,
    source: &str,
    marks: &[Mark],
    brackets: bool,
) -> egui::text::LayoutJob {
    let mut job = layout_tokens(
        ui,
        source,
        &[],
        marks,
        wgsl::tokens(source),
        brackets,
        usize::MAX,
    );
    job.wrap.max_width = f32::INFINITY;
    job
}

fn layout_tokens(
    ui: &egui::Ui,
    source: &str,
    tokens: &[Token],
    marks: &[Mark],
    lexical: impl Iterator<Item = Token>,
    color_brackets: bool,
    header_start: usize,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob {
        keep_trailing_whitespace: true,
        ..Default::default()
    };
    let base = ui.visuals().text_color();
    let font_id = TextStyle::Monospace.resolve(ui.style());
    if source.is_empty() {
        return egui::text::LayoutJob::simple(source.into(), font_id, base, f32::INFINITY);
    }
    let mut semantic = tokens
        .iter()
        .filter(|token| !token.bytes.is_empty() && source.get(token.bytes.clone()).is_some())
        .peekable();
    let mut lexical = lexical.peekable();
    let mut marks = marks.iter().peekable();
    let mut brackets = brackets::Brackets::default();
    let mut header = true;
    let mut declaration = Vec::new().into_iter().peekable();
    let mut at = 0;
    while at < source.len() {
        let (semantic_kind, semantic_end) =
            span_at(&mut semantic, at, |token| (&token.bytes, token.kind));
        let (lexical_kind, lexical_end) =
            span_at(&mut lexical, at, |token| (&token.bytes, token.kind));
        let (severity, diagnostic_end) =
            span_at(&mut marks, at, |mark| (&mark.bytes, mark.severity));
        let mut end = semantic_end
            .min(lexical_end)
            .min(diagnostic_end)
            .min(source.len());
        if header && end > header_start {
            if lexical_kind == Some(TokenKind::Comment) {
                if let Some(token) = lexical.peek().filter(|token| token.bytes.start == at) {
                    declaration = property_declarations::tokens(source, token.bytes.clone())
                        .into_iter()
                        .peekable();
                }
            } else if !source[at.max(header_start)..end].trim().is_empty() {
                header = false;
            }
        }
        let (declaration_kind, declaration_end) =
            span_at(&mut declaration, at, |token| (&token.bytes, token.kind));
        end = end.min(declaration_end);
        let (end, bracket_color) = if color_brackets
            && !matches!(lexical_kind, Some(TokenKind::Comment | TokenKind::Literal))
        {
            brackets.split(ui, source.as_bytes(), at, end)
        } else {
            (end, None)
        };
        job.append(
            &source[at..end],
            0.0,
            egui::TextFormat {
                font_id: font_id.clone(),
                color: bracket_color.unwrap_or_else(|| {
                    declaration_kind
                        .or(semantic_kind)
                        .or(lexical_kind)
                        .map_or(base, |kind| token_color(ui, kind))
                }),
                underline: severity.map_or(egui::Stroke::NONE, |severity| {
                    egui::Stroke::new(1.0, diagnostic_color(ui, severity))
                }),
                ..Default::default()
            },
        );
        at = end;
    }
    job
}

fn span_at<I: Iterator, T: Copy>(
    spans: &mut std::iter::Peekable<I>,
    at: usize,
    span: impl Fn(&I::Item) -> (&Range<usize>, T),
) -> (Option<T>, usize) {
    while let Some(value) = spans.peek() {
        let (range, kind) = span(value);
        if at < range.start {
            return (None, range.start);
        }
        if at < range.end {
            return (Some(kind), range.end);
        }
        spans.next();
    }
    (None, usize::MAX)
}

fn diagnostic_color(ui: &egui::Ui, severity: Severity) -> Color32 {
    match severity {
        Severity::Error => ui.visuals().error_fg_color,
        Severity::Warning => ui.visuals().warn_fg_color,
        Severity::Note => ui.visuals().weak_text_color(),
    }
}

pub(in crate::editor::script_editor) fn char_to_byte(text: &str, chars: usize) -> Option<usize> {
    text.char_indices()
        .map(|(byte, _)| byte)
        .chain(std::iter::once(text.len()))
        .nth(chars)
}

fn token_color(ui: &egui::Ui, kind: TokenKind) -> Color32 {
    let (dark, light) = match kind {
        TokenKind::Keyword => ([205, 164, 248], [114, 55, 155]),
        TokenKind::Type => ([138, 220, 206], [19, 105, 94]),
        TokenKind::Name => ([141, 197, 250], [27, 86, 145]),
        TokenKind::Literal => ([242, 188, 132], [150, 69, 17]),
        TokenKind::Comment => ([145, 161, 147], [70, 99, 73]),
    };
    let [red, green, blue] = if ui.visuals().dark_mode { dark } else { light };
    Color32::from_rgb(red, green, blue)
}
