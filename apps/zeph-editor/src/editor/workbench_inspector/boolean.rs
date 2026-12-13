use eframe::egui::{self, accesskit::Toggled};

pub(in crate::editor) fn property_checkbox(
    ui: &mut egui::Ui,
    label: &egui::Response,
    name: &str,
    value: &mut bool,
    mixed: bool,
    enabled: bool,
) -> egui::Response {
    let label_clicked = enabled && ui.is_enabled() && label.clicked();
    let mut checked = !mixed && *value;
    if label_clicked {
        checked = !checked;
    }
    let mut response = ui
        .add_enabled(
            enabled,
            egui::Checkbox::without_text(&mut checked).indeterminate(mixed && !label_clicked),
        )
        .labelled_by(label.id);
    if label_clicked {
        response.mark_changed();
    }
    if response.changed() {
        *value = checked;
    }
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_label(name);
        node.set_toggled(if mixed && !response.changed() {
            Toggled::Mixed
        } else {
            checked.into()
        });
    });
    response
}

#[cfg(test)]
mod tests {
    use egui::{
        Event, Key, Modifiers, PointerButton, Pos2, Rect,
        accesskit::{Action, Role, TreeUpdate},
    };

    use super::*;
    use crate::editor::workbench_inspector::{
        PropertyAction, PropertyRowOptions, property_row_with,
    };

    struct Row {
        label: egui::Response,
        checkbox: egui::Response,
        next: egui::Response,
        tree: TreeUpdate,
    }

    impl Row {
        fn node(&self, response: &egui::Response) -> &egui::accesskit::Node {
            &self
                .tree
                .nodes
                .iter()
                .find(|(id, _)| *id == response.id.accesskit_id())
                .unwrap()
                .1
        }
    }

    fn draw(
        ctx: &egui::Context,
        events: Vec<Event>,
        value: &mut bool,
        mixed: bool,
        enabled: bool,
    ) -> Row {
        let mut controls = None;
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 180.0))),
                events,
                ..Default::default()
            },
            |ui| {
                let ((label, checkbox), _) = property_row_with(
                    ui,
                    "Enabled",
                    PropertyRowOptions {
                        toggle_label: enabled,
                        action: Some(PropertyAction {
                            label: "Default",
                            enabled: false,
                            help: "Using the component default",
                        }),
                        ..Default::default()
                    },
                    |ui, label| {
                        let checkbox =
                            property_checkbox(ui, &label, "Enabled", value, mixed, enabled);
                        (label, checkbox)
                    },
                );
                controls = Some((label, checkbox, ui.button("Next")));
            },
        );
        let (label, checkbox, next) = controls.unwrap();
        Row {
            label,
            checkbox,
            next,
            tree: output.platform_output.accesskit_update.unwrap(),
        }
    }

    fn press(key: Key) -> Vec<Event> {
        [true, false]
            .map(|pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            })
            .to_vec()
    }

    fn click(pos: Pos2) -> Vec<Event> {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![Event::PointerMoved(pos), button(true), button(false)]
    }

    #[test]
    fn inspector_boolean_has_one_named_keyboard_stop() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut value = false;
        let row = draw(&ctx, press(Key::Tab), &mut value, false, true);
        assert_eq!(row.tree.focus, row.checkbox.id.accesskit_id());
        assert!(!row.node(&row.label).supports_action(Action::Focus));
        let node = row.node(&row.checkbox);
        assert_eq!(node.role(), Role::CheckBox);
        assert_eq!(node.label(), Some("Enabled"));
        assert!(node.labelled_by().contains(&row.label.id.accesskit_id()));
        assert_eq!(node.toggled(), Some(Toggled::False));
        assert!(!row.checkbox.changed());

        let row = draw(&ctx, press(Key::Space), &mut value, false, true);
        assert!(row.checkbox.changed() && value);
        assert_eq!(row.node(&row.checkbox).toggled(), Some(Toggled::True));
        let row = draw(&ctx, press(Key::Tab), &mut value, false, true);
        assert_eq!(row.tree.focus, row.next.id.accesskit_id());
        assert!(value);
    }

    #[test]
    fn inspector_boolean_label_and_box_resolve_mixed_and_respect_disabled_state() {
        for enabled in [true, false] {
            for use_label in [true, false] {
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                let mut value = false;
                let row = draw(&ctx, vec![], &mut value, true, enabled);
                assert_eq!(row.node(&row.checkbox).toggled(), Some(Toggled::Mixed));
                assert_eq!(row.node(&row.checkbox).is_disabled(), !enabled);
                assert!(!row.checkbox.changed());
                let target = if use_label { &row.label } else { &row.checkbox };
                let row = draw(&ctx, click(target.rect.center()), &mut value, true, enabled);
                assert_eq!(row.checkbox.changed(), enabled);
                assert_eq!(value, enabled);
                let state = if enabled {
                    Toggled::True
                } else {
                    Toggled::Mixed
                };
                assert_eq!(row.node(&row.checkbox).toggled(), Some(state));
                if !enabled {
                    let row = draw(&ctx, press(Key::Tab), &mut value, true, false);
                    assert_eq!(row.tree.focus, row.next.id.accesskit_id());
                }
            }
        }
    }
}
