use std::iter;

use eframe::egui;

use super::Editor;
use crate::editor::actions::{REDO, UNDO};

impl Editor {
    pub(super) fn edit_history_panel(&mut self, ui: &mut egui::Ui) {
        let undo = self.session.undo_history();
        let redo = self.session.redo_history();
        let current = undo.len();
        let count = current + redo.len() + 1;
        let unavailable = if current > 0 {
            self.action_unavailable(UNDO)
        } else if count > 1 {
            self.action_unavailable(REDO)
        } else {
            None
        };
        if let Some(reason) = unavailable {
            ui.weak(reason);
        }

        let height = ui.spacing().interact_size.y;
        let stride = height + ui.spacing().item_spacing.y;
        let available = ui.available_height().max(0.0);
        let id = ui.make_persistent_id("edit-history-position");
        let position = (self.session.revision(), current, count);
        let last_position = ui.data_mut(|data| {
            let last = data.get_temp::<(u64, usize, usize)>(id);
            data.insert_temp(id, position);
            last
        });
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("edit-history-rows")
            .max_height(available);
        if last_position != Some(position) {
            let maximum =
                (count as f32 * stride - ui.spacing().item_spacing.y - available).max(0.0);
            let centered = current as f32 * stride - (available - height) * 0.5;
            scroll = scroll.vertical_scroll_offset(centered.clamp(0.0, maximum));
        }

        let labels = iter::once("Starting state").chain(undo).chain(redo.rev());
        let mut target = None;
        scroll.show_rows(ui, height, count, |ui, visible| {
            for (position, label) in labels.enumerate().skip(visible.start).take(visible.len()) {
                let selected = position == current;
                let mut button = egui::Button::selectable(selected, "")
                    .left_text(label)
                    .truncate()
                    .min_size(egui::vec2(ui.available_width(), height));
                if selected {
                    button = button.right_text("Current").sense(egui::Sense::hover());
                } else if position > current {
                    button = button.shortcut_text("Undone");
                }
                let response = ui
                    .add_enabled(selected || unavailable.is_none(), button)
                    .on_hover_text(label);
                if response.clicked() {
                    target = Some(position);
                }
            }
        });

        if let Some(target) = target {
            let action = if target < current { UNDO } else { REDO };
            for _ in 0..current.abs_diff(target) {
                if let Err(error) = self.invoke_action(action, None) {
                    self.error = Some(format!("Edit History: {error:#}"));
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
    use zeph_render::editing::{EditCommand, EditSession};

    use super::*;

    #[test]
    fn edit_history_rows_jump_across_edits_and_respect_active_transactions() -> Result<()> {
        let session = EditSession::read_manifest(
            &br#"{
                "version":1,"title":"Original project","default_scene":"main",
                "scenes":[{"id":"main","title":"Original scene","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}}]
            }"#[..],
        )?;
        let root = tempfile::tempdir()?;
        let mut editor = Editor::from_session(session, root.path(), None);
        let original = editor.session.manifest_json()?;
        editor.apply_edit(EditCommand::SetProjectTitle {
            title: "Changed project".into(),
        })?;
        editor.apply_edit(EditCommand::SetSceneTitle {
            scene: "main".into(),
            title: "Changed scene".into(),
        })?;
        let changed = editor.session.manifest_json()?;
        let labels: Vec<_> = editor.session.undo_history().map(str::to_owned).collect();
        assert_ne!(labels[0], labels[1]);

        let ctx = egui::Context::default();
        let frame = |editor: &mut Editor, events| {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320.0, 240.0))),
                    events,
                    ..Default::default()
                },
                |ui| editor.edit_history_panel(ui),
            )
        };
        let click = |editor: &mut Editor, pos| {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(editor, vec![Event::PointerMoved(pos), button(true)]);
            frame(editor, vec![button(false)]);
            frame(editor, vec![])
        };

        let output = frame(&mut editor, vec![]);
        let first = text_position(&output, &labels[0]);
        let second = text_position(&output, &labels[1]);
        assert!(first.y < second.y);
        assert_same_row(&output, "Current", &labels[1]);

        editor.session.begin_transaction()?;
        let output = frame(&mut editor, vec![]);
        click(&mut editor, text_position(&output, "Starting state"));
        assert_eq!(editor.session.manifest_json()?, changed);
        editor.session.cancel_transaction()?;

        let output = frame(&mut editor, vec![]);
        let output = click(&mut editor, text_position(&output, "Starting state"));
        assert_eq!(editor.session.manifest_json()?, original);
        assert_same_row(&output, "Current", "Starting state");
        assert!(text_position(&output, &labels[0]).y < text_position(&output, &labels[1]).y);
        assert_same_row(&output, "Undone", &labels[0]);

        let output = click(&mut editor, text_position(&output, &labels[1]));
        assert_eq!(editor.session.manifest_json()?, changed);
        assert_same_row(&output, "Current", &labels[1]);
        Ok(())
    }

    fn assert_same_row(output: &FullOutput, marker: &str, label: &str) {
        assert!((text_position(output, marker).y - text_position(output, label).y).abs() < 8.0);
    }

    fn text_position(output: &FullOutput, label: &str) -> Pos2 {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {label}"))
    }
}
