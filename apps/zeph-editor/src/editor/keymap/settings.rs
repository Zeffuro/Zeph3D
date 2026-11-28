use eframe::egui;

use super::{GROUPS, Keymap, Shortcuts, action_label};

const COMMAND_LABEL: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

impl Keymap {
    pub(in crate::editor) fn show(&mut self, ui: &mut egui::Ui) {
        let mut draft = self.draft.take().unwrap_or_else(|| self.current.clone());
        let filter = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("Filter commands or shortcuts")
                .desired_width(f32::INFINITY)
                .char_limit(128),
        );
        ui.weak(format!(
            "Type a shortcut such as {COMMAND_LABEL}+Shift+F. Clear the field to unbind."
        ));
        ui.horizontal_wrapped(|ui| {
            let changed = draft != self.current;
            if ui
                .add_enabled(changed, egui::Button::new("Apply"))
                .clicked()
            {
                self.error = self
                    .apply(draft.clone())
                    .err()
                    .map(|error| format!("{error:#}"));
            }
            if ui
                .add_enabled(changed, egui::Button::new("Revert edits"))
                .clicked()
            {
                draft = self.current.clone();
                self.error = None;
            }
            if ui.button("Reset defaults").clicked() {
                draft = Shortcuts::default();
                self.error = None;
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();
        let mut list = egui::ScrollArea::vertical()
            .id_salt("shortcut-list")
            .auto_shrink([false, false]);
        if filter.changed() {
            list = list.vertical_scroll_offset(0.0);
        }
        list.show(ui, |ui| {
            shortcut_rows(ui, &mut draft, &self.current, &self.query.to_lowercase())
        });
        self.draft = (draft != self.current).then_some(draft);
    }
}

fn shortcut_rows(ui: &mut egui::Ui, draft: &mut Shortcuts, current: &Shortcuts, query: &str) {
    let width = ui.available_width();
    let columns = (width >= 370.0).then(|| {
        let shortcut = (width * 0.52).min(300.0);
        (width - shortcut - ui.spacing().item_spacing.x, shortcut)
    });
    let mut found = false;
    for &(group, actions) in GROUPS {
        let mut show_heading = true;
        for &(id, _) in actions {
            let label = action_label(id).expect("registered shortcut");
            let binding = draft.bindings.get(id).map_or("", String::as_str);
            let saved = current.bindings.get(id).map_or("", String::as_str);
            let display = display_chord(saved);
            let mut value = if binding == saved {
                display.clone()
            } else {
                binding.to_owned()
            };
            let matches = query.is_empty() || {
                let terms =
                    format!("{group} {label} {id} {binding} {saved} {display}").to_lowercase();
                query.split_whitespace().all(|word| terms.contains(word))
            };
            if !matches {
                continue;
            }
            found = true;
            if show_heading {
                ui.add_space(4.0);
                ui.strong(group);
                show_heading = false;
            }
            let response = ui
                .push_id(id, |ui| {
                    if let Some((command_width, shortcut_width)) = columns {
                        ui.horizontal(|ui| {
                            let row_height = ui.spacing().interact_size.y;
                            let label = ui.add_sized(
                                [command_width, row_height],
                                egui::Label::new(label).halign(egui::Align::Min).wrap(),
                            );
                            ui.add_sized([shortcut_width, row_height], shortcut_field(&mut value))
                                .labelled_by(label.id)
                        })
                        .inner
                    } else {
                        let label = ui.label(label);
                        ui.add(shortcut_field(&mut value)).labelled_by(label.id)
                    }
                })
                .inner;
            if response.changed() {
                draft.bindings.insert(id.to_owned(), value);
            }
        }
    }
    if !found {
        ui.weak("No matching shortcuts");
    }
}

fn display_chord(chord: &str) -> String {
    let Some((modifier, tail)) = chord.split_once('+') else {
        return chord.to_owned();
    };
    if ["command", "cmd", "ctrl"]
        .iter()
        .any(|alias| modifier.eq_ignore_ascii_case(alias))
    {
        format!("{COMMAND_LABEL}+{tail}")
    } else {
        chord.to_owned()
    }
}

fn shortcut_field(value: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(value)
        .desired_width(f32::INFINITY)
        .hint_text("Unassigned")
        .id_salt("binding")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::keymap::{RUN_SPECIFIC_SCENE, SAVE_COPY, parse_chord};

    #[test]
    fn shortcut_editor_keeps_binding_text_readable_in_narrow_preferences() -> anyhow::Result<()> {
        let project = tempfile::tempdir()?;
        let (mut keymap, error) = Keymap::load(project.path());
        assert!(error.is_none());
        keymap.query = format!("play {COMMAND_LABEL}+shift+f5");
        let current_chord = format!("{COMMAND_LABEL}+Shift+F5");
        let ctx = egui::Context::default();
        let draw = |keymap: &mut Keymap, width, events| {
            ctx.run_ui(
                egui::RawInput {
                    focused: true,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 420.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| keymap.show(ui),
            )
        };
        for width in [420.0, 285.0] {
            let output = draw(&mut keymap, width, Vec::new());
            assert!(text_location(&output, &current_chord).is_some());
            assert!(text_location(&output, "Shift+F6").is_none());
        }
        let click = |keymap: &mut Keymap, pos| {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            draw(
                keymap,
                285.0,
                vec![egui::Event::PointerMoved(pos), button(true)],
            );
            draw(keymap, 285.0, vec![button(false)]);
        };
        let chord = text_location(&draw(&mut keymap, 285.0, Vec::new()), &current_chord)
            .expect("full standalone chord");
        click(&mut keymap, chord);
        let output = draw(
            &mut keymap,
            285.0,
            vec![
                egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: Some(egui::Key::A),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
                egui::Event::Text("Alt+Shift+F8".into()),
            ],
        );
        assert!(text_location(&draw(&mut keymap, 285.0, Vec::new()), "Alt+Shift+F8").is_some());
        assert!(text_location(&output, "Alt+Shift+F8").is_some());
        assert_eq!(
            keymap.shortcut(RUN_SPECIFIC_SCENE),
            Some(parse_chord("Ctrl+Shift+F5")?)
        );
        let apply =
            text_location(&draw(&mut keymap, 285.0, Vec::new()), "Apply").expect("apply shortcut");
        click(&mut keymap, apply);
        let (reopened, _) = Keymap::load(project.path());
        assert_eq!(
            reopened.shortcut(RUN_SPECIFIC_SCENE),
            Some(parse_chord("Alt+Shift+F8")?)
        );
        assert_eq!(reopened.current.bindings[SAVE_COPY], "Command+Shift+S");
        Ok(())
    }

    fn text_location(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    let bounds = text.visual_bounding_rect();
                    clipped
                        .clip_rect
                        .contains_rect(bounds)
                        .then(|| bounds.center())
                }
                _ => None,
            })
    }
}
