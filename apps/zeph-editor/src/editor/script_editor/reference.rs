use std::sync::OnceLock;

use eframe::egui;

use super::files::Kind;

const MANUAL: &str = include_str!("../../../../../docs/script-api.md");

struct Topic {
    kind: Kind,
    title: &'static str,
    prose: String,
    code: &'static str,
    search: String,
}

fn topics() -> &'static [Topic] {
    static TOPICS: OnceLock<Vec<Topic>> = OnceLock::new();
    TOPICS.get_or_init(parse_manual)
}

fn parse_manual() -> Vec<Topic> {
    let mut topics = Vec::new();
    for section in MANUAL.split("\n## ").skip(1) {
        let Some((language, entries)) = section.split_once('\n') else {
            continue;
        };
        let Some(kind) = Kind::ALL
            .into_iter()
            .find(|kind| kind.name() == language.trim())
        else {
            continue;
        };
        for entry in entries.split("\n### ").skip(1) {
            let Some((title, body)) = entry.split_once('\n') else {
                continue;
            };
            let Some((before, fence)) = body.split_once("```") else {
                continue;
            };
            let Some((code, after)) = fence.split_once("```") else {
                continue;
            };
            let Some((_, code)) = code.split_once('\n') else {
                continue;
            };
            let title = title.trim().trim_matches('`');
            let code = code.trim_end();
            let prose = [before.trim(), after.trim()]
                .into_iter()
                .filter(|paragraph| !paragraph.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            let search = format!("{title}\n{prose}\n{code}").to_lowercase();
            topics.push(Topic {
                kind,
                title,
                prose,
                code,
                search,
            });
        }
    }
    topics
}

fn symbol_at(text: &str, caret: usize) -> Option<&str> {
    let byte = text
        .char_indices()
        .map(|(byte, _)| byte)
        .chain(std::iter::once(text.len()))
        .nth(caret)?;
    let part = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':');
    let start = text.as_bytes()[..byte]
        .iter()
        .rposition(|&byte| !part(byte))
        .map_or(0, |byte| byte + 1);
    let end = text.as_bytes()[byte..]
        .iter()
        .position(|&byte| !part(byte))
        .map_or(text.len(), |index| byte + index);
    let token = text[start..end].trim_matches(['.', ':']);
    (!token.is_empty()).then_some(token)
}

fn lookup(kind: Kind, symbol: &str) -> Option<&'static Topic> {
    let candidates = || topics().iter().filter(|topic| topic.kind == kind);
    let separator = if kind == Kind::Luau { "." } else { "::" };
    candidates()
        .filter(|topic| {
            symbol == topic.title
                || symbol
                    .strip_prefix(topic.title)
                    .is_some_and(|rest| rest.starts_with(separator))
                || kind == Kind::Rust
                    && symbol
                        .strip_suffix(topic.title)
                        .is_some_and(|rest| rest.ends_with(separator))
        })
        .max_by_key(|topic| topic.title.len())
        .or_else(|| {
            if kind != Kind::Rust || symbol.contains(separator) {
                return None;
            }
            let mut matches = candidates().filter(|topic| {
                topic
                    .title
                    .rsplit_once(separator)
                    .is_some_and(|(_, leaf)| leaf == symbol)
            });
            let first = matches.next()?;
            matches.next().is_none().then_some(first)
        })
}

fn matches_query(topic: &Topic, query: &str) -> bool {
    query
        .split_whitespace()
        .all(|word| topic.search.contains(word))
}

pub(in crate::editor) struct Reference {
    kind: Kind,
    query: String,
    selected: Option<&'static str>,
    focus_search: bool,
    reveal_selected: bool,
}

impl Reference {
    pub(super) fn new(kind: Kind, source: Option<(&str, usize)>) -> Self {
        let selected = source
            .and_then(|(text, caret)| symbol_at(text, caret))
            .and_then(|symbol| lookup(kind, symbol))
            .map(|topic| topic.title);
        Self {
            kind,
            query: String::new(),
            selected,
            focus_search: true,
            reveal_selected: true,
        }
    }

    pub(in crate::editor) fn show(&mut self, ctx: &egui::Context) -> bool {
        let screen = ctx.content_rect().size();
        let size = egui::vec2(
            (screen.x - 44.0).clamp(200.0, 660.0),
            (screen.y - 194.0).clamp(120.0, 360.0),
        );
        let modal = egui::Modal::new(egui::Id::new("script-api-reference")).show(ctx, |ui| {
            ui.set_width(size.x);
            ui.heading("Script API Reference");
            let previous = self.kind;
            ui.horizontal(|ui| {
                for kind in Kind::ALL {
                    ui.selectable_value(&mut self.kind, kind, kind.name());
                }
            });
            if previous != self.kind {
                self.query.clear();
                self.selected = None;
                self.focus_search = true;
                self.reveal_selected = true;
            }
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search API")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            if search.changed() {
                self.selected = None;
                self.reveal_selected = true;
            }
            let query = self.query.trim().to_lowercase();
            let mut matches: Vec<_> = topics()
                .iter()
                .filter(|topic| topic.kind == self.kind && matches_query(topic, &query))
                .collect();
            if !query.is_empty() {
                matches.sort_by_key(|topic| {
                    let title = topic.title.to_lowercase();
                    (!title.eq(&query), !title.contains(&query))
                });
            }
            self.selected = self
                .selected
                .filter(|&title| matches.iter().any(|topic| topic.title == title))
                .or_else(|| matches.first().map(|topic| topic.title));
            let reveal = std::mem::take(&mut self.reveal_selected);
            ui.separator();
            ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Min), |ui| {
                ui.set_height(size.y);
                let list_width = (size.x * 0.34).max(90.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(list_width, size.y),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(list_width);
                        egui::ScrollArea::vertical()
                            .id_salt("topics")
                            .max_width(list_width)
                            .max_height(size.y)
                            .show(ui, |ui| {
                                for topic in &matches {
                                    let selected = self.selected == Some(topic.title);
                                    let row = ui.add(
                                        egui::Button::selectable(selected, topic.title).truncate(),
                                    );
                                    if row.clicked() {
                                        self.selected = Some(topic.title);
                                    }
                                    if reveal && selected {
                                        row.scroll_to_me(None);
                                    }
                                    row.on_hover_text(topic.title);
                                }
                            });
                    },
                );
                ui.add_space(8.0);
                let width = ui.available_width();
                ui.allocate_ui_with_layout(
                    egui::vec2(width, size.y),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(width);
                        if let Some(topic) = matches
                            .into_iter()
                            .find(|topic| self.selected == Some(topic.title))
                        {
                            egui::ScrollArea::vertical()
                                .id_salt(("detail", topic.title))
                                .max_width(width)
                                .max_height(size.y)
                                .show(ui, |ui| show_topic(ui, topic));
                        } else {
                            ui.weak("No matching API topics.");
                        }
                    },
                );
            });
            ui.separator();
            if ui.button("Close").clicked() {
                ui.close();
            }
        });
        modal.should_close()
    }
}

fn show_topic(ui: &mut egui::Ui, topic: &Topic) {
    ui.heading(topic.title);
    for paragraph in topic.prose.split("\n\n") {
        ui.label(paragraph.replace('`', ""));
    }
    ui.add(egui::Label::new(egui::RichText::new(topic.code).monospace()).wrap());
    if ui.button("Copy code").clicked() {
        ui.ctx().copy_text(topic.code.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_script_api_covers_every_manual_topic_without_duplicate_titles() {
        let headings = MANUAL
            .lines()
            .filter(|line| line.starts_with("### "))
            .count();
        assert_eq!(topics().len(), headings);
        for kind in Kind::ALL {
            let entries: Vec<_> = topics().iter().filter(|topic| topic.kind == kind).collect();
            assert!(entries.len() >= 5, "{}", kind.name());
            for (index, topic) in entries.iter().enumerate() {
                assert!(
                    !topic.prose.is_empty() && !topic.code.is_empty(),
                    "{}",
                    topic.title
                );
                assert!(
                    !entries[..index]
                        .iter()
                        .any(|other| other.title == topic.title)
                );
            }
        }
    }

    #[test]
    fn script_api_lookup_resolves_paths_at_the_caret_and_matches_search_words() {
        let source = "-- ✦\nlocal events = gameplay.ui_events[1]";
        let caret = source.split_once("events[1]").unwrap().0.chars().count();
        let selected = Reference::new(Kind::Luau, Some((source, caret)));
        assert_eq!(selected.selected, Some("gameplay.ui_events"));
        assert_eq!(
            lookup(Kind::Rust, "crate::ui_widgets::activation_name")
                .unwrap()
                .title,
            "ui_widgets::activation_name"
        );
        assert_eq!(
            lookup(Kind::Rust, "activation_name").unwrap().title,
            "ui_widgets::activation_name"
        );
        assert!(lookup(Kind::Luau, "gameplay.ui_events_extra").is_none());
        assert!(matches_query(
            lookup(Kind::Luau, "gameplay.ui_events").unwrap(),
            "ui_events gameplay"
        ));
    }

    #[test]
    fn script_api_modal_keeps_its_heading_inside_the_viewport() {
        for extent in [egui::vec2(800.0, 560.0), egui::vec2(520.0, 400.0)] {
            let ctx = egui::Context::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, extent);
            let mut reference = Reference::new(Kind::Luau, None);
            let mut output = egui::FullOutput::default();
            for _ in 0..3 {
                output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        assert!(!reference.show(ui.ctx()));
                    },
                );
            }
            let area = ctx
                .memory(|memory| memory.area_rect("script-api-reference"))
                .unwrap();
            assert!(
                screen.contains_rect(area),
                "{area:?} extends past {screen:?}"
            );
            assert!(output.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Text(text)
                    if text.galley.text() == "Script API Reference" && screen.contains(text.pos))
            }));
        }
    }
}
