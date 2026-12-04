use eframe::egui;

use super::{Action, Dialog, property_reader};
use crate::editor::{keymap::consume_plain_key, script_editor::language::snippet_layout};

#[derive(Clone, Copy)]
struct Entry {
    action: Action,
    label: &'static str,
    detail: &'static str,
    keywords: &'static str,
}

const PROPERTY: Entry = Entry {
    action: Action::Property,
    label: "Inspector property",
    detail: "Declare a value that level designers can set in the Inspector.",
    keywords: "setting default slider entity field",
};

const RUST: [Entry; 18] = [
    PROPERTY,
    Entry {
        action: Action::RustUpdate,
        label: "Fixed-update module",
        detail: "Add the Rust entry points for a new fixed-update script.",
        keywords: "starter template tick",
    },
    Entry {
        action: Action::RustPosition,
        label: "Read position",
        detail: "Read the attached entity’s local translation.",
        keywords: "actor transform self_position",
    },
    Entry {
        action: Action::RustMove,
        label: "Move entity",
        detail: "Set the attached entity’s local translation.",
        keywords: "actor position transform set_self_position",
    },
    Entry {
        action: Action::RustReadProperty,
        label: "Read property",
        detail: "Read an Inspector property during fixed update.",
        keywords: "property field setting",
    },
    Entry {
        action: Action::RustInputActions,
        label: "Input actions",
        detail: "Read a player’s held, pressed and released states by action name.",
        keywords: "keyboard mouse controller gamepad touch binding input::action signal_beacon",
    },
    Entry {
        action: Action::RustOutline,
        label: "Outline settings",
        detail: "Read and change the attached entity’s Outline during fixed update.",
        keywords: "outline::get outline::set color width stroke pixelated hover",
    },
    Entry {
        action: Action::RustEntityProperties,
        label: "Entity properties",
        detail: "Use props::get and props::set for declared script fields. Use entity_properties for component fields.",
        keywords: "runtime settings inspector props::get props::set entity_properties::get entity_properties::set transform rotation scale",
    },
    Entry {
        action: Action::RustEntityReferences,
        label: "Entity references",
        detail: "Use entities::get to access assigned entities, including their active animation state and transition inputs.",
        keywords: "assigned target entity field entities::get move translation rotation scale outline animation animator",
    },
    Entry {
        action: Action::RustRuntimeEntities,
        label: "3D ray queries",
        detail: "Cast a ray during fixed update and get the entity it hit.",
        keywords: "physics raycast runtime entity runtime_entities::cast_ray_3d translation",
    },
    Entry {
        action: Action::RustRuntimeProperties,
        label: "Runtime entity properties",
        detail: "Read and edit entities returned by rays, triggers or prefab spawning.",
        keywords: "runtime child hierarchy field transform outline animation state",
    },
    Entry {
        action: Action::RustTriggerEvents,
        label: "Trigger events",
        detail: "Read which entities entered, exited, or interacted with a trigger during fixed update.",
        keywords: "sensor overlap actor runtime_entities::trigger_events",
    },
    Entry {
        action: Action::RustVisualPointerEvents,
        label: "Visual pointer events",
        detail: "Read when the pointer enters or exits a visual. Enable Visual Pointer Events in Scene Settings.",
        keywords: "hover cursor mouse entered exited runtime_entities::visual_pointer_events",
    },
    Entry {
        action: Action::RustWorldSelection,
        label: "World selection",
        detail: "Read the focused world entity and its activation during this fixed update.",
        keywords: "keyboard controller focus activate runtime_entities::world_selection",
    },
    Entry {
        action: Action::RustPrefabSpawn,
        label: "Prefab spawning",
        detail: "Spawn an assigned prefab and get a live entity on the next fixed update.",
        keywords: "instantiate instance despawn world runtime_entities::prefab_spawn",
    },
    Entry {
        action: Action::RustGameplay,
        label: "Gameplay variables",
        detail: "Read and write values declared in Scene Settings or Project Settings.",
        keywords: "state score hud inventory values gameplay::integer",
    },
    Entry {
        action: Action::RustGameplayCatalog,
        label: "Gameplay catalog",
        detail: "Read project items, quests and dialogue by ID.",
        keywords: "database authored records inventory catalog::item catalog::quest catalog::dialogue",
    },
    Entry {
        action: Action::RustUiWidgets,
        label: "UI widget access",
        detail: "Read button signals and update named widgets during fixed update.",
        keywords: "hud button signal visibility ui_widgets",
    },
];

const LUAU: [Entry; 4] = [
    PROPERTY,
    Entry {
        action: Action::EntityUpdate,
        label: "Entity fixed update",
        detail: "Add the fixed-update callback for an attached entity script.",
        keywords: "hook template actor tick",
    },
    Entry {
        action: Action::SceneUpdate,
        label: "Scene fixed update",
        detail: "Add the fixed-update callback for a scene-wide script.",
        keywords: "hook template actor tick",
    },
    Entry {
        action: Action::LuauAnimationReference,
        label: "Read animation state",
        detail: "Read a referenced entity's active state. Its animation graph declares the transition inputs a script can set.",
        keywords: "assigned target entity component animator transition input",
    },
];

fn matching(rust: bool, query: &str) -> Vec<Entry> {
    let query = query.to_ascii_lowercase();
    let entries: &[Entry] = if rust { &RUST } else { &LUAU };
    entries
        .iter()
        .copied()
        .filter(|entry| {
            let label = entry.label.to_ascii_lowercase();
            let detail = entry.detail.to_ascii_lowercase();
            query.split_whitespace().all(|word| {
                label.contains(word) || detail.contains(word) || entry.keywords.contains(word)
            })
        })
        .collect()
}

impl Dialog {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        source: &str,
        bracket_colors: bool,
    ) -> Option<(usize, String)> {
        let bounds = ui.ctx().content_rect();
        let width = (bounds.width() - 48.0).clamp(180.0, 860.0);
        let body_height = (bounds.height() - 156.0).clamp(146.0, 412.0);
        let compact = width < 590.0;
        ui.set_width(width);
        ui.heading("Insert script code");
        ui.add_space(6.0);

        let search_id = ui.make_persistent_id("snippet-search");
        let (direction, enter) = if ui.memory(|memory| memory.has_focus(search_id)) {
            ui.input_mut(|input| {
                let next = consume_plain_key(&mut input.events, egui::Key::ArrowDown);
                let previous = consume_plain_key(&mut input.events, egui::Key::ArrowUp);
                let enter = consume_plain_key(&mut input.events, egui::Key::Enter);
                (isize::from(next) - isize::from(previous), enter)
            })
        } else {
            (0, false)
        };
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.search)
                .id(search_id)
                .return_key(None)
                .char_limit(96)
                .desired_width(f32::INFINITY)
                .hint_text("Search snippets"),
        );
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
        if search.changed() {
            self.error = None;
        }
        let rows = matching(self.rust, &self.search);
        if !rows.is_empty() {
            let previous = rows.iter().position(|entry| entry.action == self.action);
            let next = previous.map_or(0, |index| {
                index.saturating_add_signed(direction).min(rows.len() - 1)
            });
            self.select(rows[next].action);
        }
        ui.add_space(8.0);
        let scroll_to_selection = direction != 0 || search.changed();
        let allowed = if compact {
            let list_height = (body_height * 0.34).clamp(52.0, 120.0);
            let used = self.show_list(ui, &rows, list_height, scroll_to_selection);
            ui.separator();
            self.show_details(ui, &rows, source, bracket_colors, body_height - used - 8.0)
        } else {
            let list_width = 200.0;
            let detail_width = width - list_width - ui.spacing().item_spacing.x * 3.0 - 2.0;
            ui.allocate_ui_with_layout(
                egui::vec2(width, body_height),
                egui::Layout::left_to_right(egui::Align::Min),
                |ui| {
                    ui.set_height(body_height);
                    ui.allocate_ui_with_layout(
                        egui::vec2(list_width, body_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(list_width);
                            self.show_list(ui, &rows, body_height, scroll_to_selection);
                        },
                    );
                    ui.separator();
                    ui.allocate_ui_with_layout(
                        egui::vec2(detail_width, body_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(detail_width);
                            self.show_details(ui, &rows, source, bracket_colors, body_height)
                        },
                    )
                    .inner
                },
            )
            .inner
        };
        if let Some(error) = &self.error {
            let color = ui.visuals().error_fg_color;
            message(ui, error, color);
        }
        ui.separator();
        let footer_height = ui.spacing().interact_size.y;
        let insert = ui
            .allocate_ui_with_layout(
                egui::vec2(width, footer_height),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let insert = ui
                        .add_enabled(allowed, egui::Button::new("Insert"))
                        .clicked();
                    if ui.button("Cancel").clicked() {
                        ui.close();
                    }
                    insert
                },
            )
            .inner;
        if insert || (enter && allowed && self.action != Action::Property) {
            match self.proposal(source) {
                Ok(edit) => return Some(edit),
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
        None
    }

    fn select(&mut self, action: Action) {
        if self.action != action {
            self.action = action;
            self.error = None;
        }
    }

    fn show_list(&mut self, ui: &mut egui::Ui, rows: &[Entry], height: f32, scroll: bool) -> f32 {
        egui::ScrollArea::vertical()
            .id_salt("snippet-results")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if rows.is_empty() {
                    ui.weak("No matching snippets");
                }
                for entry in rows {
                    let selected = self.action == entry.action;
                    let row = ui.add(
                        egui::Button::selectable(selected, entry.label)
                            .wrap_mode(egui::TextWrapMode::Truncate)
                            .min_size(egui::vec2(ui.available_width(), 24.0)),
                    );
                    if selected && scroll {
                        row.scroll_to_me(Some(egui::Align::Center));
                    }
                    if row.clicked() {
                        self.select(entry.action);
                    }
                }
            })
            .inner_rect
            .height()
    }

    fn show_details(
        &mut self,
        ui: &mut egui::Ui,
        rows: &[Entry],
        source: &str,
        bracket_colors: bool,
        height: f32,
    ) -> bool {
        let Some(entry) = rows.iter().find(|entry| entry.action == self.action) else {
            return false;
        };
        ui.heading(entry.label);
        ui.label(entry.detail);
        ui.add_space(7.0);
        if self.action == Action::Property {
            egui::ScrollArea::vertical()
                .id_salt("snippet-property-form")
                .max_height((height - 72.0).max(50.0))
                .show(ui, |ui| self.property.show(ui, self.rust));
            return true;
        }
        let snippet = match self.action {
            Action::EntityUpdate | Action::SceneUpdate | Action::LuauAnimationReference => {
                self.luau_snippet(source)
            }
            Action::RustReadProperty => {
                property_reader::pick(ui, source, &mut self.property_to_read)
            }
            _ => self.rust_proposal(source).map(|(_, text)| text),
        };
        match snippet {
            Ok(snippet) => {
                let height = (height - 86.0).max(44.0);
                egui::Frame::canvas(ui.style())
                    .inner_margin(10)
                    .show(ui, |ui| {
                        egui::ScrollArea::both()
                            .id_salt(("snippet-preview", entry.label))
                            .max_height(height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                let job = snippet_layout(ui, &snippet, self.rust, bracket_colors);
                                ui.add(
                                    egui::Label::new(job)
                                        .wrap_mode(egui::TextWrapMode::Extend)
                                        .selectable(true),
                                );
                            });
                    });
                true
            }
            Err(error) => {
                let color = ui.visuals().weak_text_color();
                message(ui, &error.to_string(), color);
                false
            }
        }
    }
}

fn message(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.add(
        egui::Label::new(egui::RichText::new(text).color(color))
            .wrap_mode(egui::TextWrapMode::Truncate),
    )
    .on_hover_text(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_snippet_search_matches_terms_and_respects_the_language() {
        let result = matching(true, "KeyBOARD released");
        assert_eq!(result.len(), 1);
        assert!(result[0].action == Action::RustInputActions);
        assert!(matching(false, "keyboard").is_empty());
        let result = matching(true, "outline pixelated");
        assert_eq!(result.len(), 1);
        assert!(result[0].action == Action::RustOutline);
        let result = matching(true, "visual pointer events");
        assert_eq!(result.len(), 1);
        assert!(result[0].action == Action::RustVisualPointerEvents);
        assert_eq!(matching(false, "  fixed  update  ").len(), 2);
        assert_eq!(matching(true, "").len(), RUST.len());
        assert_eq!(matching(false, "").len(), LUAU.len());
    }

    #[test]
    fn script_snippet_modal_stays_within_the_viewport_when_filtering_and_resizing() {
        let ctx = egui::Context::default();
        let mut dialog = Dialog::new(1, true);
        for (size, query) in [
            (egui::vec2(1510.0, 930.0), ""),
            (egui::vec2(1510.0, 930.0), "keyboard"),
            (egui::vec2(590.0, 520.0), "keyboard"),
            (egui::vec2(420.0, 360.0), "keyboard"),
            (egui::vec2(1510.0, 930.0), "no-such-snippet"),
        ] {
            dialog.search = query.to_owned();
            dialog.error = (size.x == 420.0).then(|| "Invalid value ".repeat(200));
            let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut visible = egui::Rect::NOTHING;
            for _ in 0..4 {
                let _ = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(bounds),
                        ..Default::default()
                    },
                    |ui| {
                        visible = egui::Modal::new(egui::Id::new("snippet-layout-test"))
                            .show(ui.ctx(), |ui| dialog.show(ui, "#![no_std]", true))
                            .response
                            .rect;
                    },
                );
            }
            assert!(
                bounds.contains_rect(visible),
                "{query:?} {size:?}: {visible:?}"
            );
            assert!(visible.height() <= size.y - 20.0);
        }
    }

    #[test]
    fn script_snippet_keyboard_keeps_modified_text_editing_keys() {
        let event = |key, modifiers| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        };
        let modified = [
            event(egui::Key::Enter, egui::Modifiers::ALT),
            event(egui::Key::ArrowDown, egui::Modifiers::SHIFT),
        ];
        let mut events = modified.to_vec();
        events.push(event(egui::Key::Enter, egui::Modifiers::NONE));
        assert!(consume_plain_key(&mut events, egui::Key::Enter));
        assert!(!consume_plain_key(&mut events, egui::Key::ArrowDown));
        assert_eq!(events, modified);
    }
}
