use std::path::PathBuf;

use anyhow::Result;
use eframe::egui;
use zeph_render::editing::EditSession;

use super::Snapshot;

const PAGE_BYTES: usize = 64 * 1024;
const LINE_LOOKBACK: usize = 1024;

pub(super) struct Comparison {
    pub snapshot: Snapshot,
    pub path: PathBuf,
    pub fingerprint: blake3::Hash,
    pub copy_changed: bool,
    revision: u64,
    saved_revision: u64,
    current: Result<Pages>,
    draft: Result<Pages>,
    difference: Option<Difference>,
}

struct Difference {
    byte: usize,
    line: usize,
}

impl Difference {
    fn first(current: &str, draft: &str) -> Option<Self> {
        let shared = current
            .bytes()
            .zip(draft.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        if shared == current.len() && shared == draft.len() {
            return None;
        }
        // Differing Unicode scalars can start with the same UTF-8 bytes.
        let byte = current.floor_char_boundary(shared);
        let line = 1 + current[..byte].bytes().filter(|&b| b == b'\n').count();
        Some(Self { byte, line })
    }
}

impl Comparison {
    pub fn new(
        snapshot: Snapshot,
        path: PathBuf,
        fingerprint: blake3::Hash,
        session: &EditSession,
    ) -> Self {
        let current = session.manifest_json().and_then(|bytes| {
            let value: serde_json::Value = serde_json::from_slice(&bytes)?;
            Ok(Pages::new(serde_json::to_string_pretty(&value)?))
        });
        let draft = serde_json::to_string_pretty(&snapshot.manifest)
            .map(Pages::new)
            .map_err(anyhow::Error::from);
        let difference = match (&current, &draft) {
            (Ok(a), Ok(b)) => Difference::first(&a.body, &b.body),
            _ => None,
        };
        Self {
            snapshot,
            path,
            fingerprint,
            copy_changed: false,
            revision: session.revision(),
            saved_revision: session.saved_revision(),
            current,
            draft,
            difference,
        }
    }

    pub fn matches_session(&self, session: &EditSession) -> bool {
        self.revision == session.revision() && self.saved_revision == session.saved_revision()
    }

    pub fn navigation(&mut self, ui: &mut egui::Ui) {
        let (Ok(current), Ok(draft)) = (&mut self.current, &mut self.draft) else {
            return;
        };
        if let Some(difference) = &self.difference {
            if ui
                .button("First difference")
                .on_hover_text("Jump to the first text change in both copies.")
                .clicked()
            {
                current.jump(difference.byte);
                draft.jump(difference.byte);
            }
            ui.weak(format!("Line {}", difference.line));
        } else {
            ui.weak("Same content");
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, height: f32) {
        ui.columns(2, |columns| {
            show_pane(
                &mut columns[0],
                "Current project",
                "current project",
                &mut self.current,
                height,
            );
            show_pane(
                &mut columns[1],
                "Recovery copy",
                "recovery draft",
                &mut self.draft,
                height,
            );
        });
    }
}

fn show_pane(ui: &mut egui::Ui, title: &str, name: &str, pages: &mut Result<Pages>, height: f32) {
    ui.strong(title)
        .on_hover_text("Text captured when this comparison opened.");
    match pages {
        Ok(pages) => pages.show(ui, name, height),
        Err(error) => {
            ui.colored_label(ui.visuals().error_fg_color, format!("{error:#}"));
        }
    }
}

struct Pages {
    body: String,
    boundaries: Vec<usize>,
    page: usize,
    reset_scroll: bool,
    mark: Option<usize>,
    reveal: bool,
}

impl Pages {
    fn new(body: String) -> Self {
        let mut boundaries = vec![0];
        let mut start = 0;
        while body.len() - start > PAGE_BYTES {
            let mut end = body.floor_char_boundary(start + PAGE_BYTES);
            let near_end = body.ceil_char_boundary(end - LINE_LOOKBACK);
            if let Some(newline) = body[near_end..end].rfind('\n') {
                end = near_end + newline + 1;
            }
            boundaries.push(end);
            start = end;
        }
        boundaries.push(body.len());
        Self {
            body,
            boundaries,
            page: 0,
            reset_scroll: true,
            mark: None,
            reveal: false,
        }
    }

    fn text(&self, page: usize) -> &str {
        &self.body[self.boundaries[page]..self.boundaries[page + 1]]
    }

    fn jump(&mut self, byte: usize) {
        let starts = &self.boundaries[..self.boundaries.len() - 1];
        self.page = starts.partition_point(|&start| start <= byte) - 1;
        self.mark = Some(self.body[starts[self.page]..byte].chars().count());
        self.reveal = true;
    }

    fn show(&mut self, ui: &mut egui::Ui, name: &str, height: f32) {
        ui.push_id(name, |ui| {
            let last = self.boundaries.len() - 2;
            if last > 0 {
                let old = self.page;
                ui.horizontal_wrapped(|ui| {
                    if page_button(ui, "First", name, self.page > 0) {
                        self.page = 0;
                    }
                    if page_button(ui, "Previous", name, self.page > 0) {
                        self.page -= 1;
                    }
                    if page_button(ui, "Next", name, self.page < last) {
                        self.page += 1;
                    }
                    if page_button(ui, "Last", name, self.page < last) {
                        self.page = last;
                    }
                    ui.weak(format!("Page {} of {}", self.page + 1, last + 1));
                });
                if old != self.page {
                    self.reset_scroll = true;
                    self.mark = None;
                    self.reveal = false;
                }
            }
            let width = ui.available_width();
            let mut area = egui::ScrollArea::both()
                .id_salt("text")
                .max_height(height)
                .animated(false);
            if std::mem::take(&mut self.reset_scroll) {
                area = area.scroll_offset(egui::Vec2::ZERO);
            }
            area.show(ui, |ui| {
                let mut text = self.text(self.page);
                let output = egui::TextEdit::multiline(&mut text)
                    .code_editor()
                    .lock_focus(false)
                    .desired_width(width)
                    .show(ui);
                ui.ctx().accesskit_node_builder(output.response.id, |node| {
                    node.set_label(format!("{name} comparison text"));
                    node.set_read_only();
                });
                if let Some(index) = self.mark {
                    let mut cursor = egui::text::CCursor::new(index);
                    cursor.prefer_next_row = true;
                    let caret = output
                        .galley
                        .pos_from_cursor(cursor)
                        .translate(output.galley_pos.to_vec2());
                    let mut marker = caret;
                    marker.set_width(caret.height() * 0.55);
                    if std::mem::take(&mut self.reveal) {
                        ui.scroll_to_rect(marker, Some(egui::Align::Center));
                    }
                    ui.painter().rect_stroke(
                        marker,
                        1.0,
                        (1.5, ui.visuals().warn_fg_color),
                        egui::StrokeKind::Outside,
                    );
                }
            });
        });
    }
}

fn page_button(ui: &mut egui::Ui, label: &str, name: &str, enabled: bool) -> bool {
    let response = ui.add_enabled(enabled, egui::Button::new(label));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_label(format!("{label} {name} page"));
    });
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_first_difference_targets_the_character_in_each_page() {
        let prefix = format!(
            "{}\n{}\n{}",
            "a".repeat(PAGE_BYTES - 40),
            "x".repeat(90),
            "界".repeat(108)
        );
        let mut current = Pages::new(format!("{prefix}語\n{}", "z".repeat(PAGE_BYTES)));
        let mut draft = Pages::new(format!("{prefix}誌\n{}", "b".repeat(PAGE_BYTES)));
        let difference = Difference::first(&current.body, &draft.body).unwrap();
        assert_eq!((difference.line, difference.byte), (3, prefix.len()));
        for (pane, expected) in [(&mut current, '語'), (&mut draft, '誌')] {
            pane.jump(difference.byte);
            assert_eq!(pane.page, 1);
            assert_eq!(
                pane.text(pane.page).chars().nth(pane.mark.unwrap()),
                Some(expected)
            );
        }
        assert!(Difference::first("same", "same").is_none());
    }

    #[test]
    fn recovery_first_difference_handles_different_page_breaks_at_the_change() {
        let prefix = "x".repeat(PAGE_BYTES - 1);
        let mut a = Pages::new(format!("{prefix}\nend"));
        let mut b = Pages::new(format!("{prefix}界end"));
        let diff = Difference::first(&a.body, &b.body).unwrap();
        a.jump(diff.byte);
        b.jump(diff.byte);
        assert_eq!((a.page, a.mark), (0, Some(PAGE_BYTES - 1)));
        assert_eq!((b.page, b.mark), (1, Some(0)));
        let mut shorter = Pages::new(prefix.clone());
        shorter.jump(Difference::first(&prefix, &b.body).unwrap().byte);
        assert_eq!(shorter.mark, Some(prefix.len()));
    }

    #[test]
    fn recovery_comparison_pages_cover_every_byte_without_splitting_utf8() {
        let prefix = format!("{}\n", "x".repeat(PAGE_BYTES - 40));
        let body = format!(
            "{prefix}{}界{}last",
            "x".repeat(PAGE_BYTES - 1),
            "界".repeat(PAGE_BYTES)
        );
        let pages = Pages::new(body.clone());
        let contents: Vec<_> = (0..pages.boundaries.len() - 1)
            .map(|page| pages.text(page))
            .collect();
        assert_eq!(contents[0], prefix);
        assert!(
            contents
                .iter()
                .all(|text| !text.is_empty() && text.len() <= PAGE_BYTES)
        );
        assert_eq!(contents.concat(), body);
        assert!(contents.last().unwrap().ends_with("last"));
        assert_eq!(Pages::new("{}".into()).text(0), "{}");
    }

    #[test]
    fn recovery_comparison_pages_navigate_each_accessible_pane_independently() {
        use egui::accesskit::{Action, ActionRequest, TreeId};

        let context = egui::Context::default();
        context.enable_accesskit();
        let prefix = format!("{}\n", "entity\n".repeat(PAGE_BYTES / 4));
        let mut current = Pages::new(format!("{prefix}Current tail"));
        let mut draft = Pages::new(format!("{prefix}Recovered tail"));
        let draw = |current: &mut Pages, draft: &mut Pages, events| {
            context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(850.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.columns(2, |panes| {
                        current.show(&mut panes[0], "current project", 200.0);
                        draft.show(&mut panes[1], "recovery draft", 200.0);
                    });
                },
            )
        };
        let tree = draw(&mut current, &mut draft, vec![])
            .platform_output
            .accesskit_update
            .unwrap();
        let activate = |name| {
            let (id, _) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(name))
                .unwrap();
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: *id,
                data: None,
            })]
        };
        draw(
            &mut current,
            &mut draft,
            activate("Last recovery draft page"),
        );
        assert_eq!(current.page, 0);
        assert!(draft.text(draft.page).ends_with("Recovered tail"));
        draw(
            &mut current,
            &mut draft,
            activate("Last current project page"),
        );
        assert!(current.text(current.page).ends_with("Current tail"));
        assert!(draft.text(draft.page).ends_with("Recovered tail"));
    }
}
