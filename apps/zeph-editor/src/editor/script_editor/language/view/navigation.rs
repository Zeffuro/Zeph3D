use eframe::egui::{self, Key, Modifiers, TextEdit};

use super::{Language, ScriptDocument, source_id};
use crate::editor::script_editor::language::protocol::Source;

#[derive(Default)]
pub(in crate::editor::script_editor::language) struct Navigation {
    load_revision: Option<u64>,
    line_input: Option<LineInput>,
    jump: Option<usize>,
}

struct LineInput {
    text: String,
    focus: bool,
}

impl Navigation {
    pub(in crate::editor::script_editor::language) fn clear(&mut self) {
        *self = Self::default();
    }

    fn for_document(&mut self, load_revision: u64) -> &mut Self {
        if self.load_revision != Some(load_revision) {
            self.clear();
            self.load_revision = Some(load_revision);
        }
        self
    }

    pub(super) fn jump(&mut self, load_revision: u64, byte: usize) {
        let navigation = self.for_document(load_revision);
        navigation.jump = Some(byte);
        navigation.line_input = None;
    }

    pub(super) fn take_jump(&mut self, load_revision: u64) -> Option<usize> {
        self.for_document(load_revision).jump.take()
    }
}

impl Language {
    pub(in crate::editor::script_editor) fn jump_to_line(
        &mut self,
        open: &ScriptDocument,
        line: usize,
    ) -> bool {
        let Some(byte) = line_start(&open.text, line) else {
            return false;
        };
        self.jump_to_byte(open, byte);
        true
    }

    pub(in crate::editor::script_editor) fn jump_to_byte(
        &mut self,
        open: &ScriptDocument,
        byte: usize,
    ) {
        self.navigation.jump(open.revision, byte);
        self.close_completions();
    }

    pub(in crate::editor::script_editor) fn go_to_line(
        &mut self,
        ui: &mut egui::Ui,
        open: &ScriptDocument,
        load_revision: u64,
    ) {
        let id = source_id(open, load_revision);
        let input_id = id.with("go-to-line");
        let shortcut = ui.memory(|memory| memory.has_focus(id))
            && ui.input_mut(|input| input.consume_key(Modifiers::CTRL, Key::G));
        if shortcut {
            self.open_go_to_line(load_revision);
        }
        let navigation = self.navigation.for_document(load_revision);
        let Some(line_input) = &mut navigation.line_input else {
            return;
        };
        let response = egui::Area::new(input_id.with("dialog"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .movable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        ui.heading("Go to Line");
                        ui.horizontal(|ui| line_prompt(ui, open, line_input, input_id))
                            .inner
                    })
                    .inner
            });
        let (byte, cancel) = response.inner;
        if let Some(byte) = byte {
            navigation.jump(load_revision, byte);
        } else if cancel
            || ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape))
            || ui.input(|input| {
                input.pointer.any_pressed()
                    && input
                        .pointer
                        .interact_pos()
                        .is_some_and(|pos| !response.response.rect.contains(pos))
            })
        {
            navigation.line_input = None;
            ui.memory_mut(|memory| memory.request_focus(id));
        }
    }

    pub(in crate::editor::script_editor) fn open_go_to_line(&mut self, load_revision: u64) {
        self.navigation.for_document(load_revision).line_input = Some(LineInput {
            text: String::new(),
            focus: true,
        });
        self.close_completions();
    }
}

fn line_prompt(
    ui: &mut egui::Ui,
    open: &ScriptDocument,
    line_input: &mut LineInput,
    input_id: egui::Id,
) -> (Option<usize>, bool) {
    if line_input.focus && !ui.is_sizing_pass() {
        ui.memory_mut(|memory| memory.request_focus(input_id));
    }
    let enter = ui.memory(|memory| memory.has_focus(input_id))
        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
    let input = ui.add(
        TextEdit::singleline(&mut line_input.text)
            .id(input_id)
            .desired_width(120.0)
            .hint_text("Line number"),
    );
    if line_input.focus {
        input.request_focus();
        line_input.focus = ui.is_sizing_pass();
    }
    let byte = line_input
        .text
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|line| line_start(&open.text, line));
    let go = ui
        .add_enabled(byte.is_some(), egui::Button::new("Go"))
        .clicked();
    (byte.filter(|_| go || enter), ui.button("Cancel").clicked())
}

pub(super) fn line_start(text: &str, one_based_line: usize) -> Option<usize> {
    Source::new(text)
        .line(one_based_line.checked_sub(1)?)
        .map(|(byte, _)| byte)
}
