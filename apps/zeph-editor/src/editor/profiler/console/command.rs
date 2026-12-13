use std::mem;

use anyhow::{Result, ensure};
use eframe::egui;

use crate::editor::{
    Editor,
    control::select_authored_entity,
    profiler::{LogLevel, LogLink, LogLocation, LogTarget, Profiler, bound_message, push_log},
    scene_entities,
};

mod catalog;
mod edit;
mod prompt;
use catalog::Command;
pub(super) use prompt::Prompt;

const MSAA_WARNING: &str = "MSAA 4× unavailable on this device";

enum RunButton {
    Inline,
    Menu { clicked: bool },
}

const HISTORY: usize = 32;
const CHAR_LIMIT: usize = 2048;
const LIST_LIMIT: usize = 12;

impl Profiler {
    fn note_console_command(
        &mut self,
        message: &str,
        targets: impl IntoIterator<Item = LogTarget>,
    ) {
        let (prefix, overflow_hash) = bound_message(message, &self.log_hasher);
        push_log(
            &mut self.logs,
            LogLevel::Status,
            prefix,
            overflow_hash,
            None,
            LogLink::for_message(prefix, targets),
        );
    }
}

impl Editor {
    pub(in crate::editor) fn show_interactive_console(
        &mut self,
        ui: &mut egui::Ui,
        msaa_unavailable: bool,
    ) -> Option<LogTarget> {
        let height = ui.spacing().interact_size.y + 6.0;
        let narrow = ui.available_width() < 170.0;
        let compact = ui.available_height() < (if msaa_unavailable { 5.0 } else { 4.0 }) * height
            || ui.available_width() < 420.0;
        if msaa_unavailable && !compact {
            ui.colored_label(ui.visuals().warn_fg_color, MSAA_WARNING);
        }
        let mut copy = false;
        let mut prompt = mem::take(&mut self.profiler.console.command);
        let command = egui::Panel::bottom("console-command")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 2)))
            .exact_size(height)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut run = RunButton::Inline;
                    if compact {
                        (copy, run) = self.console_actions(
                            ui,
                            narrow,
                            msaa_unavailable,
                            !prompt.input.trim().is_empty(),
                        );
                    }
                    prompt.show(ui, run, |input| self.console_suggestions(input))
                })
                .inner
            })
            .inner;
        self.profiler.console.command = prompt;
        if let Some(command) = command {
            self.profiler.console.query.clear();
            self.profiler.console.level = None;
            self.profiler
                .note_console_command(&format!("> {command}"), []);
            if let Err(error) = self.run_console_command(ui.ctx(), &command) {
                self.profiler
                    .note_command_error(&format!("{error:#}"), Some(&self.selected));
            }
        }
        let timestamps = self.extensions.current().console_timestamps;
        if compact {
            self.profiler.console_messages(ui, timestamps, copy)
        } else {
            self.profiler.show_console(
                ui,
                self.preview.as_ref().map(|p| p.adapter_name()),
                timestamps,
            )
        }
    }

    fn console_actions(
        &mut self,
        ui: &mut egui::Ui,
        narrow: bool,
        msaa_unavailable: bool,
        can_run: bool,
    ) -> (bool, RunButton) {
        let mut copy = false;
        let mut run = false;
        let console = &self.profiler.console;
        let filtered = console.level.is_some() || !console.query.trim().is_empty();
        let label = match (narrow, filtered, msaa_unavailable) {
            (true, _, true) => "!",
            (true, _, false) => "...",
            (false, true, true) => "Filtered !",
            (false, false, true) => "Filters !",
            (false, true, false) => "Filtered",
            (false, false, false) => "Filters",
        };
        let filters = ui.add(egui::Button::new(label).selected(filtered));
        ui.ctx().accesskit_node_builder(filters.id, |node| {
            if narrow {
                node.set_label("Console actions");
            }
            if msaa_unavailable {
                node.set_description(MSAA_WARNING);
            }
        });
        egui::Popup::menu(&filters)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(232.0);
                if msaa_unavailable {
                    ui.colored_label(ui.visuals().warn_fg_color, MSAA_WARNING);
                }
                if narrow && ui.add_enabled(can_run, egui::Button::new("Run")).clicked() {
                    run = true;
                    ui.close();
                }
                copy = self
                    .profiler
                    .console_filters(ui, self.preview.as_ref().map(|p| p.adapter_name()));
            });
        filters.on_hover_ui(|ui| {
            if msaa_unavailable {
                ui.colored_label(ui.visuals().warn_fg_color, MSAA_WARNING);
            }
            if narrow {
                ui.label("Run a command");
            }
            ui.label("Search, filter, copy or clear Console messages");
        });
        (
            copy,
            if narrow {
                RunButton::Menu { clicked: run }
            } else {
                RunButton::Inline
            },
        )
    }

    fn run_console_command(&mut self, ctx: &egui::Context, command: &str) -> Result<()> {
        let (raw_name, args) = split_argument(command);
        let name = raw_name.to_ascii_lowercase();
        match catalog::lookup(&name) {
            Some(Command::Help) if args.is_empty() => {
                for line in catalog::help() {
                    self.profiler.note_console_command(line, []);
                }
            }
            Some(Command::Clear) if args.is_empty() => self.profiler.logs.clear(),
            Some(Command::Scene) => {
                ensure!(!args.is_empty(), "Use scene <id>. Type scenes to list IDs.");
                ensure!(
                    self.finish_ui_widget_input(ctx),
                    "Finish the current widget edit first."
                );
                self.activate_scene_tab(args.to_owned())?;
            }
            Some(Command::Entity | Command::Deselect) => {
                let id = if name == "select" {
                    ensure!(
                        !args.is_empty(),
                        "Use select <id>. Type entities to list IDs."
                    );
                    Some(args)
                } else {
                    ensure!(args.is_empty(), "Use deselect without arguments.");
                    None
                };
                ensure!(
                    self.finish_ui_widget_input(ctx),
                    "Finish the current widget edit first."
                );
                select_authored_entity(self, id, false)?;
                self.select_ui_widget(None)?;
                Self::request_ui_inspector(ctx);
            }
            Some(Command::Scenes) => {
                let filter = args.to_lowercase();
                let entries = self
                    .session
                    .project()
                    .scenes
                    .iter()
                    .filter(|scene| matches_entry(&filter, &scene.id, &scene.title))
                    .map(|scene| (format!("{} ({})", scene.id, scene.title), None));
                log_entries(&mut self.profiler, entries, "No matching scenes");
            }
            Some(Command::Entities) => {
                let filter = args.to_lowercase();
                let entities = scene_entities(&self.session, &self.selected)
                    .map_or(&[][..], |scene| scene.entities.as_slice());
                let entries = entities
                    .iter()
                    .filter(|entity| matches_entry(&filter, &entity.id, &entity.name))
                    .map(|entity| {
                        (
                            format!("{} ({})", entity.id, entity.name),
                            Some(LogTarget::Entity(LogLocation {
                                scene: self.selected.clone(),
                                entity: entity.id.clone(),
                            })),
                        )
                    });
                log_entries(&mut self.profiler, entries, "No matching entities");
            }
            Some(Command::Actions) => {
                let filter = args.to_lowercase();
                let entries: Vec<_> = self
                    .project_search_actions()
                    .filter(|(id, label, _, _)| matches_entry(&filter, id, label))
                    .take(LIST_LIMIT + 1)
                    .map(|(id, label, _, reason)| {
                        let mut line = format!("{id} ({label})");
                        if let Some(reason) = reason {
                            line.push_str("  ");
                            line.push_str(reason);
                        }
                        (line, None)
                    })
                    .collect();
                log_entries(&mut self.profiler, entries, "No matching actions");
            }
            Some(Command::Transform) => {
                let (target, operation) = edit::transform(&name, args)?;
                self.apply_entity_transform(target, operation)?;
            }
            Some(Command::Set) => edit::set(self, args)?,
            Some(Command::Edit) => {
                let (id, arguments) = split_argument(args);
                ensure!(
                    !id.is_empty() && !arguments.is_empty(),
                    "Use edit <action-id> {{arguments}}."
                );
                self.apply_action_arguments(id, arguments)?;
            }
            Some(Command::Action(id)) if args.is_empty() => self.start_action(id, ctx)?,
            Some(_) => anyhow::bail!("Use {name} without arguments."),
            None => {
                ensure!(
                    args.is_empty(),
                    "Type help for command syntax. Action IDs open their usual editor controls."
                );
                if raw_name.contains('/') {
                    self.invoke_action(raw_name, None)?;
                } else {
                    self.start_action(&name, ctx)?;
                }
            }
        }
        Ok(())
    }
}

fn split_argument(input: &str) -> (&str, &str) {
    input
        .split_once(char::is_whitespace)
        .map_or((input, ""), |(first, rest)| (first, rest.trim()))
}

fn matches_entry(filter: &str, id: &str, label: &str) -> bool {
    filter.is_empty() || id.to_lowercase().contains(filter) || label.to_lowercase().contains(filter)
}

fn log_entries(
    profiler: &mut Profiler,
    entries: impl IntoIterator<Item = (String, Option<LogTarget>)>,
    empty: &str,
) {
    let mut entries = entries.into_iter().peekable();
    if entries.peek().is_none() {
        profiler.note_console_command(empty, []);
    }
    for (message, link) in entries.by_ref().take(LIST_LIMIT) {
        profiler.note_console_command(&message, link);
    }
    if entries.peek().is_some() {
        profiler.note_console_command("More results. Add a filter to narrow the list.", []);
    }
}

#[cfg(test)]
mod tests;
