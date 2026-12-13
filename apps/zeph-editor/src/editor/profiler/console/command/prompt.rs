use std::{collections::VecDeque, mem};

use eframe::egui::{self, Key, Modifiers};

use super::{CHAR_LIMIT, HISTORY, RunButton, catalog::SUGGESTION_LIMIT};
use crate::editor::profiler::push_bounded;

#[derive(Default)]
pub(in crate::editor::profiler::console) struct Prompt {
    pub(super) input: String,
    pub(super) history: VecDeque<String>,
    pub(super) recalled: Option<usize>,
    pub(super) draft: String,
    pub(super) suggestions_hidden: bool,
}

impl Prompt {
    pub(super) fn recall(&mut self, up: bool) -> bool {
        self.recalled = match (self.recalled, up) {
            (None, true) if !self.history.is_empty() => {
                self.draft.clone_from(&self.input);
                Some(self.history.len() - 1)
            }
            (Some(index), true) => Some(index.saturating_sub(1)),
            (Some(index), false) if index + 1 < self.history.len() => Some(index + 1),
            (Some(_), false) => {
                self.input = mem::take(&mut self.draft);
                None
            }
            (None, _) => return false,
        };
        if let Some(index) = self.recalled {
            self.input.clone_from(&self.history[index]);
        }
        self.suggestions_hidden = self.recalled.is_some();
        true
    }

    pub(super) fn submit(&mut self) -> Option<String> {
        let command = self.input.trim();
        if command.is_empty() {
            return None;
        }
        let command = command.to_owned();
        if self.history.back() != Some(&command) {
            push_bounded(&mut self.history, HISTORY, command.clone());
        }
        self.input.clear();
        self.recalled = None;
        self.draft.clear();
        self.suggestions_hidden = false;
        Some(command)
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        run_button: RunButton,
        suggest: impl Fn(&str) -> Vec<String>,
    ) -> Option<String> {
        let id = ui.make_persistent_id("editor-command-input");
        let focused = ui.memory(|memory| memory.has_focus(id));
        if focused {
            self.handle_keys(ui, id, &suggest);
        }
        let inline_run = matches!(run_button, RunButton::Inline);
        let width = if inline_run {
            (ui.available_width() - 42.0 - ui.spacing().item_spacing.x).max(0.0)
        } else {
            ui.available_width()
        };
        let output = egui::TextEdit::singleline(&mut self.input)
            .id(id)
            .desired_width(width)
            .hint_text(if inline_run {
                "Type help for commands"
            } else {
                "help"
            })
            .font(egui::TextStyle::Monospace)
            .char_limit(CHAR_LIMIT)
            .show(ui);
        ui.ctx()
            .accesskit_node_builder(output.response.id, |node| node.set_label("Console command"));
        if output.response.changed() {
            self.suggestions_hidden = false;
        }
        let enter = output.response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        let run = match run_button {
            RunButton::Inline => ui
                .add_enabled(!self.input.trim().is_empty(), egui::Button::new("Run"))
                .on_hover_text("Tab completes. Enter runs a command. Up and Down recall commands.")
                .clicked(),
            RunButton::Menu { clicked } => clicked,
        };
        if enter || run {
            output.response.request_focus();
            return self.submit();
        }
        if (focused || output.response.has_focus()) && !self.suggestions_hidden {
            let choices = self.choices(&suggest);
            if !choices.is_empty() {
                if output.response.has_focus() {
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            id,
                            egui::EventFilter {
                                escape: true,
                                vertical_arrows: true,
                                horizontal_arrows: true,
                                ..Default::default()
                            },
                        );
                    });
                }
                if let Some(choice) = show_choices(&output.response, &choices) {
                    self.complete(ui.ctx(), id, choice);
                    output.response.request_focus();
                }
            }
        }
        None
    }

    fn handle_keys(
        &mut self,
        ui: &mut egui::Ui,
        id: egui::Id,
        suggest: &impl Fn(&str) -> Vec<String>,
    ) {
        let recalled = ui.input_mut(|input| {
            if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                self.recall(true)
            } else {
                input.consume_key(Modifiers::NONE, Key::ArrowDown) && self.recall(false)
            }
        });
        if recalled {
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(caret_at_end(&self.input)));
            state.store(ui.ctx(), id);
        } else if !self.suggestions_hidden {
            if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
                self.suggestions_hidden = true;
            } else if ui.input(|input| input.key_pressed(Key::Tab))
                && let Some(choice) = self.choices(suggest).into_iter().next()
                && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Tab))
            {
                ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                self.complete(ui.ctx(), id, choice);
            }
        }
    }

    fn choices(&self, suggest: &impl Fn(&str) -> Vec<String>) -> Vec<String> {
        suggest(&self.input)
            .into_iter()
            .filter(|choice| {
                choice != &self.input
                    && !choice.contains(['\r', '\n'])
                    && choice.chars().count() <= CHAR_LIMIT
            })
            .take(SUGGESTION_LIMIT)
            .collect()
    }

    fn complete(&mut self, ctx: &egui::Context, id: egui::Id, choice: String) {
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let mut undoer = state.undoer();
        undoer.add_undo(&(
            state.cursor.char_range().unwrap_or_default(),
            mem::replace(&mut self.input, choice),
        ));
        let caret = caret_at_end(&self.input);
        undoer.add_undo(&(caret, self.input.clone()));
        state.cursor.set_char_range(Some(caret));
        state.set_undoer(undoer);
        state.store(ctx, id);
        self.suggestions_hidden = true;
        ctx.request_repaint();
    }
}

fn caret_at_end(text: &str) -> egui::text::CCursorRange {
    egui::text::CCursorRange::one(egui::text::CCursor::new(text.chars().count()))
}

fn show_choices(response: &egui::Response, choices: &[String]) -> Option<String> {
    let width = (response.rect.width() - 12.0).clamp(0.0, 420.0);
    egui::Popup::from_response(response)
        .align(egui::RectAlign::TOP_START)
        .gap(4.0)
        .width(width)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .show(|ui| {
            ui.set_width(width);
            ui.weak("Tab to complete");
            let mut selected = None;
            for (index, choice) in choices.iter().enumerate() {
                if ui
                    .add(
                        egui::Button::selectable(
                            index == 0,
                            egui::RichText::new(choice).monospace(),
                        )
                        .sense(egui::Sense::CLICK)
                        .truncate(),
                    )
                    .on_hover_text(choice)
                    .clicked()
                {
                    selected = Some(choice.clone());
                }
            }
            selected
        })?
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(
        ctx: &egui::Context,
        prompt: &mut Prompt,
        events: Vec<egui::Event>,
        focus: bool,
    ) -> (egui::FullOutput, Option<String>) {
        let mut submitted = None;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(500.0, 350.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::Panel::bottom("test-console").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if focus {
                            let id = ui.make_persistent_id("editor-command-input");
                            ui.memory_mut(|memory| memory.request_focus(id));
                        }
                        submitted = prompt.show(ui, RunButton::Inline, |input| {
                            ["save", "scene", "select"]
                                .into_iter()
                                .filter(|choice| !input.is_empty() && choice.starts_with(input))
                                .map(str::to_owned)
                                .collect()
                        });
                    });
                });
            },
        );
        (output, submitted)
    }

    fn key(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn label(output: &egui::FullOutput, target: &str) -> Option<egui::Pos2> {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == target => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
    }

    #[test]
    fn console_prompt_tab_completes_and_enter_submits() {
        let ctx = egui::Context::default();
        let mut prompt = Prompt::default();
        draw(&ctx, &mut prompt, Vec::new(), true);
        draw(
            &ctx,
            &mut prompt,
            vec![egui::Event::Text("se".into())],
            false,
        );
        let (output, _) = draw(&ctx, &mut prompt, Vec::new(), false);
        assert!(label(&output, "select").is_some());
        let (_, submitted) = draw(&ctx, &mut prompt, vec![key(Key::Tab)], false);
        assert_eq!(submitted, None);
        assert_eq!(prompt.input, "select");
        assert!(prompt.history.is_empty());
        let (_, submitted) = draw(&ctx, &mut prompt, vec![key(Key::Enter)], false);
        assert_eq!(submitted.as_deref(), Some("select"));
    }

    #[test]
    fn console_prompt_escape_and_recall_preserve_the_draft() {
        let ctx = egui::Context::default();
        let mut prompt = Prompt::default();
        prompt.history.push_back("help".into());
        draw(&ctx, &mut prompt, Vec::new(), true);
        draw(
            &ctx,
            &mut prompt,
            vec![egui::Event::Text("s".into())],
            false,
        );
        let (output, submitted) = draw(&ctx, &mut prompt, vec![key(Key::Escape)], false);
        assert_eq!(submitted, None);
        assert!(label(&output, "Tab to complete").is_none());
        assert_eq!(prompt.input, "s");
        draw(&ctx, &mut prompt, vec![key(Key::ArrowUp)], false);
        assert_eq!(prompt.input, "help");
        draw(&ctx, &mut prompt, vec![key(Key::ArrowDown)], false);
        assert_eq!(prompt.input, "s");
        let (output, _) = draw(&ctx, &mut prompt, Vec::new(), false);
        let scene = label(&output, "scene").expect("restored draft suggestions");
        draw(
            &ctx,
            &mut prompt,
            vec![egui::Event::PointerMoved(scene)],
            false,
        );
        for pressed in [true, false] {
            let (_, submitted) = draw(
                &ctx,
                &mut prompt,
                vec![egui::Event::PointerButton {
                    pos: scene,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
                false,
            );
            assert_eq!(submitted, None);
        }
        assert_eq!(prompt.input, "scene");
        let (_, submitted) = draw(&ctx, &mut prompt, vec![key(Key::Enter)], false);
        assert_eq!(submitted.as_deref(), Some("scene"));
    }
}
